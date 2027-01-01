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

        if let Some(inner) = cur
            .strip_prefix("classId(")
            .and_then(|s| s.strip_suffix(')'))
        {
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
        if infer_selector_name_from_context(
            &direct,
            &self.pool_value_hints,
            &self.pool_semantic_hints,
        )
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
            return self
                .pool_annotated_ref(idx)
                .unwrap_or_else(|| expr.to_string());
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
        let values = self.passed_values(self.arguments_of(va));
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
                || matches!(c, '_' | '.' | '[' | ']' | '-' | '+' | '*' | '/' | '$' | '#')
        });
        if simple {
            Some(t.to_string())
        } else {
            Some(format!("({})", t))
        }
    }

    pub(super) fn resolve_indirect_target_symbol_call_name(
        &self,
        target_expr: &str,
    ) -> Option<(String, u64)> {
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
        let is_entry_point = is_field_access(&value) || self.state.saved_fields.contains(&value);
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

    pub(super) fn emit_call(&mut self, block: &BasicBlock, at: usize, indent: usize) {
        self.total_calls += 1;
        self.call_index += 1;

        let tname = format!("t{}", self.call_index);
        let ends_path = block.succs.is_empty()
            && block.instrs[at + 1..]
                .iter()
                .all(|next| next.op == IROp::Trap);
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
        // A lower bound: a pass-through argument forwarded unchanged is missed.
        let mut prefix: Vec<(bool, String)> = DART_ARGUMENT_REGISTERS
            .iter()
            .map(|reg| match self.capped_reg_value(reg).as_ref() {
                // Untouched since entry: nothing here says this is an argument.
                Some(v) if *v == parameter_id(reg) => (false, v.clone()),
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
        let register_values: Vec<String> = self
            .passed_registers(&block.instrs[..at], &block.instrs[at].target)
            .map(|passed| self.passed_values(passed))
            .unwrap_or_else(|| prefix.into_iter().map(|(_, v)| v).collect());
        let selector_context_values = register_values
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
        let call_va = block.instrs[at].va;
        let passed_slots = self.stack_use.passed.get(&call_va).copied();
        let in_slots = (0..passed_slots.map_or(0, |passed| passed.count)).rev();
        let slot_values = in_slots.map(|slot| self.argument_expr(Argument::Slot(8 * slot)));
        let arg_values = register_values
            .into_iter()
            .filter(|_| !passed_slots.is_some_and(|passed| passed.all_arguments))
            .chain(slot_values)
            .map(|a| self.annotate_pool_refs(&a))
            .collect::<Vec<_>>();
        let args = arg_values.join(", ");

        let target = normalize_target(&block.instrs[at].target);
        if target.starts_with('x') {
            self.indirect_calls += 1;
            self.raw_register_calls += 1;

            // A dispatch-table call names its selector in the instruction
            // stream. That is recovered, not guessed, so it takes precedence
            // over every heuristic below.
            if let Some(dispatch) = self.dispatch_calls.get(&call_va).cloned() {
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
                let is_shown = |slot| {
                    let slot = Argument::Slot(slot);
                    dispatch.receiver == Some(slot) || arguments.contains(&slot)
                };
                self.drop_argument_stores(is_shown, call_va);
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
                        callee, dispatch_args, dispatch.selector_offset, arity, receiver_note
                    ),
                );
                self.clobber_call_registers();
                self.bind_call_result(tname);
                return;
            }
            self.drop_argument_stores(|_| true, call_va);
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
            let callee = callee(&block.instrs[..at], &target, &self.pool_semantic_hints);
            if let Some(stub_va) = callee.filter(|va| self.runtime_stubs.contains_key(va)) {
                self.semantic_indirect_calls += 1;
                self.target_va_symbol_calls += 1;
                self.emit_runtime_stub_call(stub_va, &tname, indent);
                return;
            }
            if let Some(rewritten_name) =
                readable_call_name_from_intent(&named_target, intent.as_deref())
            {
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
                            &format!("{binding}{}({});{}", named_target, args, suffix),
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
                        &format!("{binding}{}({});{}", named_target, args, suffix),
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
            self.emit_runtime_stub_call(stub_va, &tname, indent);
            return;
        } else {
            self.drop_argument_stores(|_| true, call_va);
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
                &format!("{binding}{}({});{}", emitted_call_name, args, suffix),
            );
        }
        self.clobber_call_registers();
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
    fn emit_runtime_stub_call(&mut self, va: u64, tname: &str, indent: usize) {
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
            self.clobber_call_registers();
        }
        if effect.writes_result {
            self.state
                .reg_values
                .insert("x0".to_string(), tname.to_string());
        }
    }

    /// Take back the lines of the stores that only pass the arguments in `shown`, since
    /// the call prints those.
    fn drop_argument_stores(&mut self, shown: impl Fn(i64) -> bool, call_va: u64) {
        let passed = self.stack_use.passed.get(&call_va);
        if passed.is_none_or(|passed| passed.read_back) {
            return;
        }
        let mut stores = std::mem::take(&mut self.argument_stores);
        stores.retain(|slot, _| shown(*slot) && self.state.outgoing.contains_key(slot));
        for line in stores.into_values().collect::<BTreeSet<_>>().iter().rev() {
            self.lines.remove(*line);
        }
    }

    fn argument_expr(&self, at: Argument) -> String {
        match at {
            Argument::Register(reg) => self.lookup_reg(reg),
            Argument::Slot(slot) => self.state.outgoing.get(&slot).cloned().unwrap_or_else(|| {
                let sp = self
                    .capped_reg_value("x15")
                    .unwrap_or_else(|| "x15".to_string());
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
    fn clobber_call_registers(&mut self) {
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
        self.argument_stores.clear();
    }
}
