impl<'a> FuncEmitter<'a> {
    fn strip_wrapped_expr(expr: &str) -> &str {
        let mut cur = expr.trim();
        while let Some(inner) = Self::strip_outer_parens_once(cur) {
            cur = inner.trim();
        }
        cur
    }

    fn is_simple_identifier_expr(expr: &str) -> bool {
        let t = expr.trim();
        !t.is_empty()
            && t.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
    }

    fn is_simple_selector_member_expr(expr: &str) -> bool {
        let t = expr.trim();
        t.contains('.')
            && t.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$' || c == '.')
    }

    /// One key for one stack slot's value: a store destination `sp[-0x10]` and
    /// a load that reads it back. An address, `(sp - 0x10)`, is not that value
    /// and gets no key; a dereference of it reaches here already folded to
    /// `sp[-0x10]` by `field_expr`.
    fn canonical_stack_slot_expr(expr: &str) -> Option<String> {
        let inner = expr.trim().strip_prefix("sp[")?.strip_suffix(']')?;
        Some(format!("sp[{}]", fmt_int(parse_expr_int(inner)?)))
    }

    fn selector_binding_key(expr: &str) -> Option<String> {
        let trimmed = Self::strip_wrapped_expr(expr);
        if trimmed.is_empty() {
            return None;
        }
        if Self::is_simple_identifier_expr(trimmed) {
            return Some(trimmed.to_string());
        }
        if Self::is_simple_selector_member_expr(trimmed) {
            return Some(trimmed.to_string());
        }
        Self::canonical_stack_slot_expr(trimmed)
    }

    fn is_simple_identifier_key(key: &str) -> bool {
        Self::is_simple_identifier_expr(key)
    }

    fn purge_selector_hints_for_base(&mut self, base: &str) {
        let prefix = format!("{base}.");
        self.state
            .selector_hints
            .retain(|k, _| k != base && !k.starts_with(&prefix));
    }

    fn propagate_selector_hints_for_base_alias(&mut self, dst_base: &str, src_base: &str) {
        if dst_base == src_base {
            return;
        }
        let src_prefix = format!("{src_base}.");
        let entries = self
            .state
            .selector_hints
            .iter()
            .filter_map(|(k, v)| {
                if k == src_base {
                    Some((dst_base.to_string(), v.clone()))
                } else {
                    k.strip_prefix(&src_prefix)
                        .map(|suffix| (format!("{dst_base}.{suffix}"), v.clone()))
                }
            })
            .collect::<Vec<_>>();
        for (k, v) in entries {
            self.state.selector_hints.insert(k, v);
        }
    }

    fn selector_hint_from_expr(&self, expr: &str) -> Option<String> {
        let mut cur = expr.trim();
        if cur.is_empty() {
            return None;
        }

        let direct = [cur.to_string()];
        if let Some(sel) = infer_selector_name_from_context(
            &direct,
            &self.pool_value_hints,
            &self.pool_semantic_hints,
        )
        .or_else(|| infer_selector_candidate_from_context(&direct, &self.pool_value_hints))
        {
            return Some(sel);
        }

        if let Some(key) = Self::selector_binding_key(cur) {
            if let Some(sel) = self.state.selector_hints.get(&key) {
                return Some(sel.clone());
            }
        }

        if let Some(inner) = cur.strip_prefix("classId(").and_then(|s| s.strip_suffix(')')) {
            if let Some(sel) = self.selector_hint_from_expr(inner) {
                return Some(sel);
            }
        }

        while let Some(inner) = Self::strip_outer_parens_once(cur) {
            cur = inner.trim();
            if cur.is_empty() {
                break;
            }
            let nested = [cur.to_string()];
            if let Some(sel) = infer_selector_name_from_context(
                &nested,
                &self.pool_value_hints,
                &self.pool_semantic_hints,
            )
            .or_else(|| infer_selector_candidate_from_context(&nested, &self.pool_value_hints))
            {
                return Some(sel);
            }
            if let Some(key) = Self::selector_binding_key(cur) {
                if let Some(sel) = self.state.selector_hints.get(&key) {
                    return Some(sel.clone());
                }
            }
        }

        None
    }

    fn selector_context_expr(&self, expr: &str) -> String {
        let trimmed = expr.trim();
        if trimmed.is_empty() {
            return expr.to_string();
        }
        let direct = [trimmed.to_string()];
        if infer_selector_name_from_context(&direct, &self.pool_value_hints, &self.pool_semantic_hints)
            .is_some()
        {
            return trimmed.to_string();
        }
        if let Some(sel) = self.selector_hint_from_expr(trimmed) {
            return format!("\"{}\"", escape_pool_string_text(&sel));
        }
        trimmed.to_string()
    }

    fn update_selector_binding_from_assignment(&mut self, lhs: &str, rhs: &str) {
        let Some(key) = Self::selector_binding_key(lhs) else {
            return;
        };

        if Self::is_simple_identifier_key(&key) {
            self.purge_selector_hints_for_base(&key);
            if let Some(rhs_key) = Self::selector_binding_key(rhs) {
                if Self::is_simple_identifier_key(&rhs_key) {
                    self.propagate_selector_hints_for_base_alias(&key, &rhs_key);
                }
            }
        }

        if let Some(sel) = self.selector_hint_from_expr(rhs) {
            self.state.selector_hints.insert(key, sel);
        } else {
            self.state.selector_hints.remove(&key);
        }
    }

    fn display_indirect_target_value(&self, target_value: &str) -> String {
        let rendered = self.annotate_pool_refs(target_value);
        if rendered == "x21.f0" || rendered == "reg21.f0" {
            return "dispatchTargetFn".to_string();
        }
        rendered
    }

    fn render_pool_value_hint(&self, expr: &str) -> String {
        let t = expr.trim();
        let Some(inner) = t.strip_prefix("pool[").and_then(|s| s.strip_suffix(']')) else {
            return expr.to_string();
        };
        let Ok(idx) = inner.trim().parse::<u64>() else {
            return expr.to_string();
        };
        let Some(value) = self.pool_value_hints.get(&idx) else {
            return self.pool_annotated_ref(idx).unwrap_or_else(|| expr.to_string());
        };
        let escaped = escape_pool_string_text(value);
        format!("\"{}\" /* pool[{}] */", escaped, idx)
    }

    /// `pool[N]` with what a non-string entry holds: an integer, or the name of a
    /// field. `None`, which leaves the plain `pool[N]`, when the name could end the
    /// comment or open a string for the scanners that read the emitted text.
    fn pool_annotated_ref(&self, idx: u64) -> Option<String> {
        let hint = self.pool_semantic_hints.get(&idx)?;
        if let Some(value) = &hint.immediate {
            return Some(format!("pool[{idx} /* imm: {value} */]"));
        }
        let field = hint.field.as_deref()?.trim();
        let printable = !field.is_empty()
            && !field.contains("*/")
            && !field.contains("/*")
            && !field
                .chars()
                .any(|c| c.is_control() || c == '"' || c == '\\');
        printable.then(|| format!("pool[{idx} {}{field} */]", Self::FIELD_ANNOTATION_OPEN))
    }

    fn annotate_pool_refs(&self, expr: &str) -> String {
        // Pool slots are resolved once, when the load lands in a register. Callers
        // downstream re-annotate their operands, so bail out on text that already
        // carries a resolved hint instead of nesting a second comment inside the first.
        if expr.contains("/* pool[")
            || expr.contains("/* \"")
            || expr.contains(Self::FIELD_ANNOTATION_OPEN)
        {
            return expr.to_string();
        }

        let normalized = normalize_pool_page_field_exprs(expr);
        let exact = self.render_pool_value_hint(&normalized);
        if exact != normalized {
            return exact;
        }

        let mut out: Vec<u8> = Vec::new();
        let bytes = normalized.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            if i + 5 <= bytes.len() && &bytes[i..i + 5] == b"pool[" {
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
                    if let Some(value) = self.pool_value_hints.get(&idx) {
                        out.extend_from_slice(b"pool[");
                        out.extend_from_slice(idx.to_string().as_bytes());
                        out.extend_from_slice(b" /* \"");
                        // A `*/` in the string would end the comment around the
                        // literal and a `/*` would nest one.
                        let literal = escape_pool_string_text(value)
                            .replace("*/", "*\\/")
                            .replace("/*", "/\\*");
                        out.extend_from_slice(literal.as_bytes());
                        out.extend_from_slice(b"\" */]");
                        i = j + 1;
                        continue;
                    }
                    if let Some(annotated) = self.pool_annotated_ref(idx) {
                        out.extend_from_slice(annotated.as_bytes());
                        i = j + 1;
                        continue;
                    }
                }
            }
            out.push(bytes[i]);
            i += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    fn extract_pool_indices(expr: &str) -> Vec<u64> {
        collect_pool_indices(expr)
    }

    fn is_generic_call_name(name: &str) -> bool {
        is_generic_symbol_placeholder(name)
    }

    /// A direct tail call: `b` to `target`, an address outside the function.
    ///
    /// Named from the table a `bl` uses, so an address that table does not name stays
    /// an address. The comment says that control does not come back.
    fn tail_call_line(&self, target: &str) -> String {
        let va = target_va(target);
        let args = va.map(|va| self.passed_list(va)).unwrap_or_default();
        let name = va
            .and_then(|va| self.symbol_names.get(&va))
            .filter(|name| !is_generic_symbol_placeholder(name))
            .map(|name| sanitize_name(name))
            .filter(|name| name.chars().any(|c| c != '_'));
        match name {
            Some(name) => format!("return {name}({args}); // tail call"),
            None => format!("return tailCall_{target}({args});"),
        }
    }

    /// The argument list of a direct call to `va`, empty when nothing says what it passes.
    fn passed_list(&self, va: u64) -> String {
        let passed = self.register_arguments.get(&va).copied();
        let values = self.passed_values(passed.unwrap_or_default());
        let printed = values.iter().map(|value| self.annotate_pool_refs(value));
        printed.collect::<Vec<_>>().join(", ")
    }

    fn is_numeric_literal_expr(expr: &str) -> bool {
        let t = expr.trim();
        if t.is_empty() {
            return false;
        }
        let rest = t.strip_prefix('-').unwrap_or(t);
        if let Some(hex) = rest.strip_prefix("0x").or_else(|| rest.strip_prefix("0X")) {
            return !hex.is_empty() && hex.chars().all(|c| c.is_ascii_hexdigit());
        }
        rest.chars().all(|c| c.is_ascii_digit())
    }

    fn render_callable_fallback_target(expr: &str) -> Option<String> {
        let t = expr.trim();
        if t.is_empty()
            || t.eq_ignore_ascii_case("null")
            || (t.starts_with('"') && t.ends_with('"'))
            || Self::is_numeric_literal_expr(t)
        {
            return None;
        }

        let simple = t.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(
                    c,
                    '_' | '.' | '[' | ']' | '-' | '+' | '*' | '/' | '$' | '#'
                )
        });
        if simple {
            Some(t.to_string())
        } else {
            Some(format!("({})", t))
        }
    }

    pub(super) fn resolve_indirect_target_symbol_call_name(&self, target_expr: &str) -> Option<(String, u64)> {
        for idx in Self::extract_pool_indices(target_expr) {
            let Some(hint) = self.pool_semantic_hints.get(&idx) else {
                continue;
            };
            let Some(va) = hint.target_va else {
                continue;
            };
            let Some(symbol) = self.symbol_names.get(&va) else {
                continue;
            };
            let call_name = sanitize_name(symbol);
            if Self::is_generic_call_name(&call_name) {
                continue;
            }
            return Some((call_name, va));
        }
        None
    }

    /// A jump whose target is no block of this function.
    ///
    /// `b 0x...` leaves the function for good, so it is a tail call to that
    /// address. `br xN` is one only when the register was loaded from a fixed
    /// field (`thread.f632`): that is an entry point, and only the callee's name
    /// is missing. Any other value may be a switch table, whose target is a
    /// block of this function that nothing here identifies.
    pub(super) fn emit_jump_out(&mut self, ins_target: &str, indent: usize) {
        let target = normalize_target(ins_target);
        if target.starts_with("0x") {
            let line = self.tail_call_line(&target);
            self.push_line(indent, &line);
            return;
        }
        let value = canonical_reg(&target).and_then(|reg| self.state.reg_values.get(&reg).cloned());
        let Some(value) = value else {
            self.unresolved_cf += 1;
            self.push_line(indent, "// unresolved jump");
            return;
        };
        let named_target = named_indirect_target(&target);
        let is_entry_point =
            is_field_access(&value) || self.state.saved_fields.contains(&value);
        // The register's name when the expression is too long to print.
        let shown = match Self::capped_expr(&value) {
            Some(value) => self.display_indirect_target_value(value),
            None => named_target.clone(),
        };
        if is_entry_point {
            self.push_line(
                indent,
                &format!("return tailCall({shown}); // indirect via: {named_target}"),
            );
        } else {
            self.unresolved_cf += 1;
            self.push_line(indent, &format!("// unresolved jump: target {shown}"));
        }
    }

    /// Render one call.
    ///
    /// The wrapper exists for the flag. A line that renders a call may also read
    /// a register an *earlier* call clobbered, and the annotation on it would
    /// say "value before this call" next to a call that is not the one meant:
    /// under the reading a reader would actually take, that is a false claim
    /// about the register's value at the call they can see. The value is right
    /// and the referent is not, which is the failure this site exists to avoid,
    /// so those reads are left bare. The flag covers `emit_runtime_stub_call`
    /// too, which renders from inside here.
    pub(super) fn emit_call(&mut self, block: &BasicBlock, at: usize, indent: usize) {
        self.rendering_call = true;
        self.emit_call_body(block, at, indent);
        self.rendering_call = false;
    }

    fn emit_call_body(&mut self, block: &BasicBlock, at: usize, indent: usize) {
        let va = block.instrs[at].va;
        self.total_calls += 1;
        self.call_index += 1;

        let tname = format!("t{}", self.call_index);
        let ends_path = block.succs.is_empty()
            && block.instrs[at + 1..].iter().all(|next| next.op == IROp::Trap);
        let binding = if ends_path {
            String::new()
        } else {
            format!("final {tname} = ")
        };
        // When nothing says which registers the callee takes, the arguments are
        // in `DartCallingConvention` order, truncated to the last position this
        // call site gives evidence for. A register still holding its entry seed
        // was never written between function entry and this call, so nothing
        // here says it is an argument: 44.7% of direct calls define no argument
        // register at all, and 96% define at most three, measured over 325,376
        // calls. Emitting a fixed six would claim an arity the code does not
        // show. Interior seeds are kept, because a later defined argument proves
        // the positions before it are part of the list.
        //
        // A lower bound: a pass-through argument forwarded unchanged is missed, and
        // stack-passed arguments are not modelled at all.
        let mut prefix: Vec<(bool, String)> = DART_ARGUMENT_REGISTERS
            .iter()
            .enumerate()
            .map(|(i, reg)| match self.capped_reg_value(reg).as_ref() {
                // Untouched since entry: nothing here says this is an argument.
                Some(v) if *v == format!("arg{i}") => (false, format!("arg{i}")),
                // The same, since the exception handler this is in was entered.
                Some(v) if *reg == "x1" && v == HANDLER_STACK_TRACE => (false, v.clone()),
                // The same, since the paths into this code met.
                Some(v) if is_own_merge_variable(v, reg) => (false, v.clone()),
                Some(v) => (true, v.clone()),
                // Invalidated, so something wrote it, but x5-x7 are also
                // general scratch in `kDartAvailableCpuRegs`, so a write is no
                // evidence of an argument. `regN` reports the gap without
                // counting towards the arity.
                None => (false, (*reg).to_string()),
            })
            .collect();
        while prefix.last().is_some_and(|(informative, _)| !informative) {
            prefix.pop();
        }
        let raw_arg_values = self
            .passed_registers(&block.instrs[..at], &block.instrs[at].target)
            .map(|passed| self.passed_values(passed))
            .unwrap_or_else(|| prefix.into_iter().map(|(_, v)| v).collect());
        let selector_context_values = raw_arg_values
            .iter()
            .map(|a| self.selector_context_expr(a))
            .collect::<Vec<_>>();
        // An argument's contents say nothing about the callee, pool metadata
        // included: r2flutter marks any identifier-shaped string `kind: selector`,
        // and a Serwalker `Code` passed as an argument names the function passed,
        // not the one called. A switchable call's selector is the
        // `CallSiteData::target_name` of the object in `IC_DATA_REG` (x5), which is
        // also an argument register, and no backend decodes that object yet.
        // Upgrade path: name from x5 once a backend reports that target_name and
        // the full switchable-call shape matched; until then arguments only feed
        // the unverified candidate below.
        let arg_values = raw_arg_values
            .iter()
            .map(|a| self.annotate_pool_refs(a))
            .collect::<Vec<_>>();
        let args = arg_values.join(", ");

        let target = normalize_target(&block.instrs[at].target);
        if target.starts_with('x') {
            self.indirect_calls += 1;
            self.raw_register_calls += 1;

            // A dispatch-table call names its selector in the instruction
            // stream. That is recovered, not guessed, so it takes precedence
            // over every heuristic below.
            if let Some(dispatch) = self.dispatch_calls.get(&va) {
                let selector = dispatch_selector_name(dispatch.selector_offset);
                // A receiver the recogniser could not find is reported as unrecovered
                // rather than given a name: any word in the receiver position reads as
                // an object the call was made on.
                let receiver = dispatch.receiver.map(|at| self.argument_expr(at));
                let arguments = &dispatch.arguments;
                let dispatch_args = arguments
                    .iter()
                    .map(|at| self.annotate_pool_refs(&self.argument_expr(*at)))
                    .collect::<Vec<_>>()
                    .join(", ");
                self.dispatch_table_calls += 1;
                // An empty list that may be missing arguments must not read as a
                // recovered zero-arity method.
                let arity = match (dispatch.complete, arguments.is_empty()) {
                    (true, _) => "",
                    (false, true) => ", args: unknown",
                    (false, false) => ", args: lower bound",
                };
                let callee = match &receiver {
                    Some(receiver) => format!("{receiver}.{selector}"),
                    None => selector.clone(),
                };
                let receiver_note = if receiver.is_some() {
                    ""
                } else {
                    ", receiver: unrecovered"
                };
                self.push_line(
                    indent,
                    &format!(
                        "{binding}{}({}); // dispatch table, selector_offset: {}{}{}",
                        callee,
                        dispatch_args,
                        dispatch.selector_offset,
                        arity,
                        receiver_note
                    ),
                );
                self.clobber_call_registers(va);
                self.bind_call_result(tname);
                return;
            }
            let named_target = named_indirect_target(&target);
            let target_value = self
                .capped_reg_value(&target)
                .unwrap_or_else(|| named_target.clone());
            // The target expression exactly as the register holds it, never a
            // selector laundered into a quoted literal. `selector_context_expr`
            // reports any selector-shaped string reachable through the
            // expression, unverified candidates included, so `str x1,[x0,#15]`
            // then `ldr x9,[x0,#15]; blr x9` with "removeAt" in x1 named the
            // call `dart.core.List.removeAt`: the field held a value some other
            // call receives, and nothing said the callee was it.
            let target_selector_intent = infer_selector_intent_from_context(
                std::slice::from_ref(&target_value),
                &self.pool_value_hints,
                &self.pool_semantic_hints,
            );
            // The callee's own evidence: its symbol name and the target
            // expression it was loaded into. Never the arguments.
            let intent = infer_call_intent(&named_target).or(target_selector_intent.clone());
            // An SDK fact about the callee outranks a heuristic rename of it. The
            // intent rewrite below fires first otherwise, and 1,180 error-stub
            // sites resolve that way and keep the Dart-call model.
            if let Some((_, target_va)) = self
                .resolve_indirect_target_symbol_call_name(&target_value)
                .filter(|(_, va)| self.runtime_stubs.contains_key(va))
            {
                self.semantic_indirect_calls += 1;
                self.target_va_symbol_calls += 1;
                self.emit_runtime_stub_call(target_va, va, &tname, indent);
                return;
            }
            if let Some(rewritten_name) = readable_call_name_from_intent(&named_target, intent.as_deref()) {
                self.semantic_indirect_calls += 1;
                let mut comments = Vec::new();
                if let Some(v) = intent {
                    comments.push(v);
                }
                comments.push(format!("indirect via: {}", named_target));
                if target_value != named_target {
                    comments.push(format!(
                        "target: {}",
                        self.display_indirect_target_value(&target_value)
                    ));
                }
                let suffix = format!(" // {}", comments.join(", "));
                self.push_line(
                    indent,
                    &format!("{binding}{}({});{}", rewritten_name, args, suffix),
                );
            } else if let Some((target_call_name, target_va)) =
                self.resolve_indirect_target_symbol_call_name(&target_value)
            {
                self.semantic_indirect_calls += 1;
                self.target_va_symbol_calls += 1;
                let target_intent =
                    infer_call_intent(&target_call_name).or(target_selector_intent.clone());
                let emitted_name =
                    readable_call_name_from_intent(&target_call_name, target_intent.as_deref())
                        .unwrap_or_else(|| target_call_name.clone());
                let mut comments = Vec::new();
                if let Some(v) = target_intent {
                    comments.push(v);
                }
                comments.push(format!("indirect via: {}", named_target));
                if target_value != named_target {
                    comments.push(format!(
                        "target: {}",
                        self.display_indirect_target_value(&target_value)
                    ));
                }
                comments.push(format!("target_va: 0x{target_va:x}"));
                if emitted_name != target_call_name {
                    comments.push(format!("was: {}", target_call_name));
                }
                let suffix = format!(" // {}", comments.join(", "));
                self.push_line(
                    indent,
                    &format!("{binding}{}({});{}", emitted_name, args, suffix),
                );
            } else {
                let mut comments = Vec::new();
                if let Some(candidate) = infer_selector_candidate_from_context(
                    &selector_context_values,
                    &self.pool_value_hints,
                ) {
                    comments.push(format!("selector candidate, unverified: {candidate}"));
                }
                if named_target != "dispatchTarget" && target_value != named_target {
                    comments.push(format!(
                        "target: {}",
                        self.display_indirect_target_value(&target_value)
                    ));
                }
                if named_target == "dispatchTarget" {
                    comments.push("indirect via: dispatchTarget".to_string());
                    let suffix = if comments.is_empty() {
                        String::new()
                    } else {
                        format!(" // {}", comments.join(", "))
                    };
                    if target_value != named_target {
                        self.push_line(
                            indent,
                            &format!(
                                "{binding}{}({});{}",
                                self.annotate_pool_refs(&target_value),
                                args,
                                suffix
                            ),
                        );
                    } else {
                        self.push_line(
                            indent,
                            &format!(
                                "{binding}{}({});{}",
                                named_target, args, suffix
                            ),
                        );
                    }
                } else if named_target == "cachedTarget"
                    || named_target.starts_with("indirectTarget")
                {
                    comments.push(format!("indirect via: {}", named_target));
                    let suffix = if comments.is_empty() {
                        String::new()
                    } else {
                        format!(" // {}", comments.join(", "))
                    };
                    self.push_line(
                        indent,
                        &format!(
                            "{binding}{}({});{}",
                            named_target, args, suffix
                        ),
                    );
                } else {
                    let target_suffix = if comments.is_empty() {
                        String::new()
                    } else {
                        format!(" // {}", comments.join(", "))
                    };
                    let fallback_target_expr = if target_value != named_target {
                        self.display_indirect_target_value(&target_value)
                    } else {
                        named_target.clone()
                    };
                    if let Some(callable_target) =
                        Self::render_callable_fallback_target(&fallback_target_expr)
                    {
                        if !comments
                            .iter()
                            .any(|c| c == &format!("indirect via: {}", named_target))
                        {
                            comments.push(format!("indirect via: {}", named_target));
                        }
                        let suffix = if comments.is_empty() {
                            String::new()
                        } else {
                            format!(" // {}", comments.join(", "))
                        };
                        self.push_line(
                            indent,
                            &format!("{binding}{}({});{}", callable_target, args, suffix),
                        );
                    } else {
                        self.push_line(
                            indent,
                            &format!(
                                "{binding}dynamicCall({}, [{}]);{}",
                                named_target, args, target_suffix
                            ),
                        );
                    }
                }
            }
        } else if let Some(stub_va) = u64::from_str_radix(target.trim_start_matches("0x"), 16)
            .ok()
            .filter(|stub_va| self.runtime_stubs.contains_key(stub_va))
        {
            self.emit_runtime_stub_call(stub_va, va, &tname, indent);
            return;
        } else {
            let call_name = if let Some(hex) = target.strip_prefix("0x") {
                if let Ok(va) = u64::from_str_radix(hex, 16) {
                    if let Some(name) = self.symbol_names.get(&va) {
                        sanitize_name(name)
                    } else {
                        format!("fn_{}", target)
                    }
                } else {
                    format!("fn_{}", target)
                }
            } else {
                format!("fn_{}", target)
            };
            let intent = infer_call_intent(&call_name);
            let emitted_call_name = readable_call_name_from_intent(&call_name, intent.as_deref())
                .unwrap_or_else(|| call_name.clone());
            if emitted_call_name != call_name {
                self.semantic_direct_calls += 1;
            }
            let mut comments = Vec::new();
            if let Some(v) = intent {
                comments.push(v);
            }
            if emitted_call_name != call_name {
                comments.push(format!("was: {}", call_name));
            }
            let suffix = if comments.is_empty() {
                String::new()
            } else {
                format!(" // {}", comments.join(", "))
            };
            self.push_line(
                indent,
                &format!(
                    "{binding}{}({});{}",
                    emitted_call_name,
                    args,
                    suffix
                ),
            );
        }
        self.clobber_call_registers(va);
        self.bind_call_result(tname);
    }

    /// Emits a call into a known runtime stub, modelled from the SDK rather than
    /// as a Dart call.
    ///
    /// Two facts differ. A `GenerateSharedStub` saves and restores every non-reserved
    /// register around its runtime call (`stub_code_compiler_arm64.cc:300,309`),
    /// so it clobbers no register, which matters because these are the commonest
    /// calls in the binary. And it defines a value only when the SDK stores the
    /// runtime result, which is the mint allocator alone: `stackOverflow` comes
    /// back having defined nothing, and the type test preserves `R0` and answers
    /// in `R7`, so binding either would claim a value that does not exist.
    fn emit_runtime_stub_call(&mut self, va: u64, call_va: u64, tname: &str, indent: usize) {
        let Some(effect) = self.runtime_stubs.get(&va).copied() else {
            return;
        };
        let name = self
            .symbol_names
            .get(&va)
            .map(|n| sanitize_name(n))
            .unwrap_or_else(|| format!("fn_0x{va:x}"));
        let args = self.passed_list(va);
        if effect.writes_result {
            self.push_line(indent, &format!("final {tname} = {name}({args});"));
        } else {
            self.push_line(indent, &format!("{name}({args});"));
        }
        if effect.preserves_registers {
            // The stub saves registers, not NZCV.
            self.state.last_cmp = None;
        } else {
            self.clobber_call_registers(call_va);
        }
        if effect.writes_result {
            self.state
                .reg_values
                .insert("x0".to_string(), tname.to_string());
        }
    }

    fn argument_expr(&self, at: Argument) -> String {
        match at {
            Argument::Register(reg) => self.lookup_reg(reg),
            Argument::Slot(slot) => self.state.outgoing.get(&slot).cloned().unwrap_or_else(|| {
                let sp = self.capped_reg_value("x15").unwrap_or_else(|| "x15".to_string());
                Self::clean_expr(Self::field_expr(&sp, slot))
            }),
        }
    }

    /// Name the result in both return registers. An unboxed double comes back in `d0` and
    /// anything else in `x0`, and the caller reads only the one the callee set.
    fn bind_call_result(&mut self, name: String) {
        self.state.reg_values.insert("d0".to_string(), name.clone());
        self.state.reg_values.insert("x0".to_string(), name);
    }

    /// Drop the bindings a call does not preserve.
    ///
    /// Called after the arguments, selector context and callee target have all
    /// been resolved, because `blr x16`/`x17`/`x30` read registers in this set.
    ///
    /// Without it a value set before a call still read as that value after it.
    /// `mov x0, x22` followed by a call left x0 bound to `null`, so a later
    /// `[x0, #-1]` rendered `null._tag`: a header read off null, which cannot
    /// happen and reads as resolved fact rather than as a gap. 2,497 such reads
    /// on one sample, against a single genuine load off NULL_REG in the whole
    /// binary.
    fn clobber_call_registers(&mut self, call_va: u64) {
        self.record_pre_call_snapshot(call_va);
        self.state
            .reg_values
            .retain(|reg, _| !is_clobbered_by_call(reg));
        self.forget_values_naming(is_clobbered_by_call);
        // NZCV is caller-saved, so a call does not preserve the comparison
        // either. Left set, `cmp` then a call then `b.eq` rendered the pre-call
        // comparison as the condition, which is the same stale-flag class as an
        // unmodelled flag writer and feeds the structurer.
        self.state.last_cmp = None;
        self.state.selector_hints.clear();
        self.state.outgoing.clear();
    }

    /// Capture what this call is about to take, immediately before it takes it.
    ///
    /// Ordering is the whole point. `clobber_call_registers` runs after the call
    /// has been rendered, so reading the state any later reads it post-call;
    /// this runs as its first statement, while every binding is still the one
    /// the call site held on entry.
    ///
    /// The two negatives fall out of where this sits rather than out of a test
    /// for them. A runtime stub whose `preserves_registers` holds never reaches
    /// `clobber_call_registers` at all, and `CALL_CLOBBERED_REGISTERS` is the
    /// volatile set from `constants_arm64.h`, so R19-R28 are absent from it.
    /// Neither can be annotated even by mistake.
    fn record_pre_call_snapshot(&mut self, call_va: u64) {
        let snapshot_id = format!("{}:{}", self.ir.function_id, self.snapshot_index);
        self.snapshot_index += 1;
        // Fixed iteration order, so nothing here depends on hash seeding.
        let mut registers: Vec<(String, String)> = Vec::new();
        let mut clobbers: Vec<(String, String)> = Vec::new();
        for reg in CALL_CLOBBERED_REGISTERS {
            // Stale by construction otherwise: this call is the most recent one
            // to touch the register, whether or not it held anything worth
            // recording.
            self.state.call_clobbers.remove(*reg);
            let Some(value) = self
                .state
                .reg_values
                .get(*reg)
                .and_then(|value| Self::capped_expr(value))
                .filter(|value| is_recordable_annotation_candidate(value))
                .map(|value| value.to_string())
            else {
                continue;
            };
            // The snapshot keeps every recordable value, not only the ones a
            // reader would be shown. A checker can then tell a value that was
            // never there from one that was there and not rendered.
            registers.push(((*reg).to_string(), value.clone()));
            if is_informative_annotation_candidate(&value) {
                clobbers.push(((*reg).to_string(), value));
            }
        }
        if clobbers.is_empty() {
            return;
        }
        for (reg, value) in clobbers {
            self.state.call_clobbers.insert(
                reg,
                CallClobber {
                    call_va,
                    value,
                    snapshot_id: snapshot_id.clone(),
                },
            );
        }
        if audit_enabled() {
            self.call_provenance.snapshots.push(ValueSnapshot {
                snapshot_id,
                site_key: SiteKey(CALL_LOSS_SITE, call_va),
                registers,
            });
        }
    }

    /// Note every unresolved read of a call-clobbered register on a line just
    /// rendered.
    ///
    /// The read has to be seen here rather than reconstructed later: this is the
    /// only moment at which the register is known to be unbound *and* known to
    /// have been unbound by a specific call. A later scan over finished text
    /// would find the same spelling and have to guess which call produced it.
    pub(super) fn record_call_annotation_anchors(&mut self, line: &str) {
        if self.state.call_clobbers.is_empty() || self.rendering_call {
            return;
        }
        let mut seen: Vec<String> = Vec::new();
        for (start, end) in Self::code_identifiers(line) {
            let Some(reg) = canonical_reg(&line[start..end]) else {
                continue;
            };
            // A read that resolved is not a loss: the register is bound, the
            // line carries a value, and there is nothing to report.
            if self.state.reg_values.contains_key(&reg) {
                continue;
            }
            if seen.contains(&reg) {
                continue;
            }
            let Some(clobber) = self.state.call_clobbers.get(&reg) else {
                continue;
            };
            seen.push(reg.clone());
            self.call_annotation_anchors.push(CallAnnotationAnchor {
                call_va: clobber.call_va,
                register: reg,
                value: clobber.value.clone(),
                snapshot_id: clobber.snapshot_id.clone(),
                line_index: self.lines.len(),
            });
        }
    }

    /// A line reduced to what the later passes cannot change: register spellings
    /// canonicalised, every other identifier blanked, punctuation and numbers
    /// kept.
    ///
    /// The rename pass rewrites `arg0` to `receiver` and `x9` to `reg9`, so
    /// neither raw text nor a token list survives it. What does survive is the
    /// shape, and that is enough to line the rendered body up against the
    /// finished one.
    fn line_alignment_signature(line: &str) -> String {
        // `clean_expr` runs over every line between the two sequences and is
        // idempotent, so normalising both sides through it lets a line that was
        // only tidied still pair with itself.
        let code = Self::clean_expr(strip_join_annotation_span(line));
        let bytes = code.as_bytes();
        let mut out = String::with_capacity(code.len());
        let mut index = 0usize;
        while index < bytes.len() {
            if !bytes[index].is_ascii_alphabetic() && bytes[index] != b'_' {
                out.push(bytes[index] as char);
                index += 1;
                continue;
            }
            let start = index;
            while index < bytes.len() && Self::is_ident_char(bytes[index] as char) {
                index += 1;
            }
            match canonical_register_spelling(&code[start..index]) {
                Some(reg) => out.push_str(&reg),
                None => out.push('#'),
            }
        }
        out
    }

    /// Map each rendered line to the finished line it became, or to `None` when
    /// a rewrite consumed it.
    ///
    /// Both sequences are the same body in the same order, because the passes
    /// between them rewrite lines in place, drop some and add others but never
    /// reorder. A resynchronising walk is therefore enough, and no pairing can
    /// cross an earlier one. `WINDOW` bounds the resync, so a run of changes
    /// longer than it costs one rendered line rather than a guess across it.
    ///
    /// Matching on content alone would be wrong. One `if (reg2 <= 0) {` looks
    /// like every other, so an anchor rendered late in a duplicated body would
    /// match the first such line in the function and annotate a site the record
    /// did not name.
    fn align_rendered_lines(rendered: &[String], finished: &[String]) -> Vec<Option<usize>> {
        const WINDOW: usize = 64;
        let render_signatures: Vec<String> =
            rendered.iter().map(|line| Self::line_alignment_signature(line)).collect();
        let finish_signatures: Vec<String> =
            finished.iter().map(|line| Self::line_alignment_signature(line)).collect();
        let mut mapping = vec![None; rendered.len()];
        let (mut left, mut right) = (0usize, 0usize);
        while left < render_signatures.len() && right < finish_signatures.len() {
            if render_signatures[left] == finish_signatures[right] {
                mapping[left] = Some(right);
                left += 1;
                right += 1;
                continue;
            }
            // Smallest combined skip that resynchronises, so a one-line
            // deletion costs one line rather than dragging the rest along.
            let mut resynced = None;
            'search: for distance in 1..WINDOW {
                for skip in 0..=distance {
                    let (l, r) = (left + skip, right + distance - skip);
                    if l < render_signatures.len()
                        && r < finish_signatures.len()
                        && render_signatures[l] == finish_signatures[r]
                    {
                        resynced = Some((l, r));
                        break 'search;
                    }
                }
            }
            match resynced {
                Some((l, r)) => {
                    left = l;
                    right = r;
                }
                // A rewrite this pass cannot see through. Drop the one rendered
                // line and keep going rather than abandoning the rest of the
                // function: both indices still only ever move forward, so the
                // alignment stays monotone and no later pairing can cross an
                // earlier one.
                None => left += 1,
            }
        }
        mapping
    }

    /// Append the pre-call value beside each unresolved read of a register an
    /// ordinary call clobbered, and record what was appended.
    ///
    /// Runs after every analysis and rewrite, and after the join pass, so the
    /// annotation binds nothing and a register already carrying a join
    /// annotation is left alone rather than given a second, competing one.
    ///
    /// Every annotation goes on the line the read was actually rendered on,
    /// found by alignment rather than by search: an anchor whose line no rewrite
    /// left intact is dropped, because the alternative is putting a real value
    /// beside a read that never lost it.
    pub(super) fn append_call_annotations(&mut self) {
        if self.call_annotation_anchors.is_empty() {
            return;
        }
        let mapping = Self::align_rendered_lines(&self.render_lines, &self.lines);
        let mut inserts: Vec<(usize, usize, String, usize)> = Vec::new();
        let mut omissions: Vec<(u64, String, String, &'static str, usize, usize)> = Vec::new();
        // Snapshotted before insertion, so an annotation cannot vouch for its own
        // identifiers. Same reason as the join site.
        let live = live_identifier_tokens(&self.lines);
        for (anchor_index, anchor) in self.call_annotation_anchors.iter().enumerate() {
            let Some(Some(line_index)) = mapping.get(anchor.line_index).copied() else {
                continue;
            };
            let line = &self.lines[line_index];
            let Some(token_end) = Self::first_register_token_end(line, &anchor.register) else {
                continue;
            };
            // The join pass ran first. Two annotations on one register spelling
            // would read as a chain of independently valid values, so the site
            // that got there first keeps it.
            if annotation_at(&line.as_bytes()[token_end..]).is_some() {
                continue;
            }
            if inserts
                .iter()
                .any(|(existing, at, _, _)| *existing == line_index && *at == token_end)
            {
                continue;
            }
            // Same capture-before-naming gap as the join and loop sites: bring the
            // spelling forward, then re-judge on the text that will be emitted.
            let value = replay_identifier_renames(&anchor.value, &self.identifier_renames);
            let reason = if !is_recordable_annotation_candidate(&value) {
                Some("not_recordable")
            } else if !is_informative_annotation_candidate(&value) {
                Some("opaque_after_rename")
            } else if !candidate_names_only_live_locals(&value, &live) {
                Some("names_absent_identifier")
            } else {
                None
            };
            if let Some(reason) = reason {
                // Accounted for, not dropped silently - same reasoning as the join and
                // loop sites, and recorded after the cheap gates for the same reason:
                // the counter answers how many annotations this rejection removed from
                // the corpus, not how many values happened to fail it.
                record_filter_rejection(
                    &mut self.call_provenance,
                    FilterRejection {
                        loss_site: CALL_LOSS_SITE,
                        site_key: SiteKey(CALL_LOSS_SITE, anchor.call_va),
                        register: anchor.register.clone(),
                        reason,
                        rendered: value,
                    },
                );
                continue;
            }
            let annotation = PRE_CALL_ANNOTATION.render(std::slice::from_ref(&value));
            let planned = inserts
                .iter()
                .filter(|(existing, _, _, _)| *existing == line_index)
                .map(|(_, _, text, _)| text.len())
                .sum::<usize>();
            // Whole or not at all, and never without a row: a span cut to fit
            // leaves an unclosed comment opener, and a drop nobody counted is
            // coverage loss that no ledger column can show.
            let omitted = if !rendered_annotation_is_safe(&annotation) {
                Some(UNSAFE_SPAN)
            } else if annotation.len() > MAX_JOIN_ANNOTATION {
                Some(ANNOTATION_BUDGET)
            } else if line.len() + planned + annotation.len() > MAX_JOIN_ANNOTATED_LINE {
                Some(LINE_BUDGET)
            } else {
                None
            };
            if let Some(reason) = omitted {
                omissions.push((
                    anchor.call_va,
                    anchor.register.clone(),
                    annotation,
                    reason,
                    line.len(),
                    planned,
                ));
                continue;
            }
            inserts.push((line_index, token_end, annotation, anchor_index));
        }
        for (call_va, register, rendered, reason, line_len, planned_len) in omissions {
            record_cap_omission(
                &mut self.call_provenance,
                CapOmissionFacts {
                    loss_site: CALL_LOSS_SITE,
                    site_key: SiteKey(CALL_LOSS_SITE, call_va),
                    register,
                    rendered,
                    budget: reason,
                    line_len,
                    planned_len,
                },
            );
        }

        // Applied from the end so an earlier insertion cannot move a later one's
        // planned offset.
        inserts.sort_unstable_by(|left, right| {
            right.0.cmp(&left.0).then_with(|| right.1.cmp(&left.1))
        });
        for (line_index, at, annotation, anchor_index) in &inserts {
            self.lines[*line_index].insert_str(*at, annotation);
            if !audit_enabled() {
                continue;
            }
            let anchor = &self.call_annotation_anchors[*anchor_index];
            self.call_provenance.records.push(PendingAnnotationRecord {
                loss_site: CALL_LOSS_SITE,
                // Both keys come off the anchor that produced this insertion,
                // never off a second walk of the IR, so the record cannot name a
                // real site that is not the site this annotation was emitted at.
                site_key: SiteKey(CALL_LOSS_SITE, anchor.call_va),
                // The rendering anchor itself, recorded so an external reader
                // can resolve it in the emitted IR rather than trust the
                // comment above.
                anchor: SiteKey(CALL_LOSS_SITE, anchor.call_va),
                register: anchor.register.clone(),
                rendered: annotation.clone(),
                candidates: vec![CandidateAttribution {
                    // One incoming path, and it is the clobbering call itself.
                    path_key: SiteKey(CALL_LOSS_SITE, anchor.call_va),
                    // The same replay the rendered text went through. Pure and
                    // deterministic, so re-applying it here cannot disagree with
                    // the span - and `VAL-PROV-COMPLETE-015` count 5 compares the
                    // two directly.
                    value: replay_identifier_renames(&anchor.value, &self.identifier_renames),
                    snapshot_id: anchor.snapshot_id.clone(),
                }],
            });
        }
        // Insertion order runs backwards; the audit is read in output order.
        self.call_provenance.records.reverse();
    }

    /// Offset just past the first token on `line` that spells `register`.
    fn first_register_token_end(line: &str, register: &str) -> Option<usize> {
        Self::code_identifiers(line)
            .find(|&(start, end)| {
                canonical_register_spelling(&line[start..end]).as_deref() == Some(register)
            })
            .map(|(_, end)| end)
    }
}
