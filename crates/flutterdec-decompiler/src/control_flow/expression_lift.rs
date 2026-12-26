use super::*;

/// Longest substituted expression a register read will inline.
///
/// Every modelled instruction builds its value out of the text of the values it
/// reads, so a register that feeds itself grows the string geometrically. A hash
/// or mixing routine is the worst case: 217 straight-line instructions of
/// `add`/`and`/`lsl` over three registers that reference each other reached a
/// one-gigabyte allocation and killed the process. There is no branch involved, so
/// no visit or depth limit applies.
///
/// Past this size the register reads as itself, which renders as `regN`. That is an
/// admitted gap, and an admitted gap is what the whole emitter prefers to a value
/// nobody can read.
///
/// A value this size still passes, so a binary operator over two of them stores
/// roughly twice the constant: the effective bound on a stored value is about
/// 2x, not 1x. Every read that substitutes into a larger expression goes through
/// `capped_reg_value`, which is what keeps that from compounding.
pub(super) const MAX_SUBSTITUTED_EXPR: usize = 512;
/// Longest join-value annotation added to one existing pseudocode line.
///
/// The cap is intentionally independent of substitution: candidates are
/// evidence, not executable expression text, and must never make a line
/// uninspectable. A site that cannot fit its whole candidate list is omitted
/// rather than truncated into an ambiguous claim.
pub(crate) const MAX_JOIN_ANNOTATION: usize = 512;
/// Maximum physical line length after a join-value annotation.
pub(crate) const MAX_JOIN_ANNOTATED_LINE: usize = 3000;

impl<'a> FuncEmitter<'a> {
    /// Resolve a register read that is consumed as a whole value.
    ///
    /// A register holding a pool slot becomes the slot's string here, so assignments,
    /// comparisons and returns read like Dart instead of like a pool index. The
    /// dereference paths below deliberately do not call this: `pool[40].f7` is a field
    /// read on the pooled object, and rendering the literal there would claim a field
    /// access on a string. Those keep `pool[<index> /* "value" */]` instead.
    /// The value bound to `reg`, unless it has grown past what is worth inlining.
    ///
    /// Every read that substitutes a value into a larger expression goes through
    /// here, so this is the single place the growth is bounded.
    pub(super) fn capped_reg_value(&self, reg: &str) -> Option<String> {
        self.state
            .reg_values
            .get(reg)
            .filter(|value| value.len() <= MAX_SUBSTITUTED_EXPR)
            .cloned()
    }

    pub(super) fn capped_expr(value: &str) -> Option<&str> {
        (value.len() <= MAX_SUBSTITUTED_EXPR).then_some(value)
    }

    /// A floating-point register with no value keeps the name the instruction gives it,
    /// because that name carries the width.
    fn resolved_reg_value(&self, reg: &str, token: &str) -> String {
        let unresolved = if is_float_reg(reg) { token.trim() } else { reg };
        let raw = Self::clean_expr(
            self.capped_reg_value(reg)
                .unwrap_or_else(|| unresolved.to_string()),
        );
        self.annotate_pool_refs(&raw)
    }

    pub(super) fn lookup_reg(&self, token: &str) -> String {
        if is_zero_reg(token) {
            return "0".to_string();
        }
        if let Some(reg) = canonical_reg(token) {
            return self.resolved_reg_value(&reg, token);
        }
        Self::clean_expr(token.trim().trim_start_matches('#').to_string())
    }

    pub(super) fn operand_expr(&self, token: &str) -> String {
        if is_zero_reg(token) {
            return "0".to_string();
        }
        if let Some(reg) = canonical_reg(token) {
            return self.resolved_reg_value(&reg, token);
        }

        if let Some(indexed) = self.indexed_expr(token) {
            return indexed;
        }

        if let Some((base, off)) = parse_mem_operand(token) {
            if base == "x29" {
                if let Some(name) = self.locals.get(&off) {
                    return name.clone();
                }
                return local_name(off);
            }

            let base_expr = self.capped_reg_value(&base).unwrap_or(base);
            return Self::clean_expr(Self::field_expr(&base_expr, off));
        }

        Self::clean_expr(token.trim().trim_start_matches('#').to_string())
    }

    /// Indexed access rendered as an element read rather than as field zero.
    ///
    /// A shift of 3 scales by the machine word, which is the element size of a
    /// list or array, so the index register holds an element index. Any other
    /// scale is stated arithmetically rather than implied.
    pub(super) fn indexed_expr(&self, token: &str) -> Option<String> {
        let operand = parse_indexed_operand(token)?;
        let base_expr = self
            .capped_reg_value(&operand.base)
            .unwrap_or_else(|| operand.base.clone());
        let index_expr = self
            .capped_reg_value(&operand.index)
            .unwrap_or_else(|| operand.index.clone());
        // A 32-bit extended index is the low half of the register, so saying so
        // is the difference between an index and a claim about one.
        let index_expr = match operand.extend {
            IndexExtend::None => index_expr,
            IndexExtend::Unsigned32 => format!("({index_expr} & 0xffffffff)"),
            IndexExtend::Signed32 => format!("signExtend32({index_expr})"),
        };
        // A shift of 3 scales by the machine word, which is the element size of
        // a list or array, so the index register holds an element index. Any
        // other scale is stated arithmetically rather than implied.
        let subscript = match operand.shift {
            0 | 3 => index_expr,
            n => format!("({} * {})", index_expr, 1u64 << n),
        };
        Some(Self::clean_expr(format!("{base_expr}[{subscript}]")))
    }

    /// Whether an arm made only of this instruction may be printed as empty.
    ///
    /// Vector work is not lifted at all. Floating-point arithmetic is, but its result
    /// lives in a register a merge forgets without the candidates an integer one leaves,
    /// so an arm that only computes one still has to say that something ran.
    pub(super) fn lifts_mnemonic(mnemonic: &str) -> bool {
        matches!(
            mnemonic,
            "mov"
                | "add"
                | "sub"
                | "mul"
                | "and"
                | "orr"
                | "eor"
                | "lsl"
                | "lsr"
                | "asr"
                | "ubfx"
                | "sbfx"
                | "sbfiz"
                | "ldur"
                | "ldr"
                | "ldrb"
                | "ldurb"
                | "ldrh"
                | "ldurh"
                | "ldrsb"
                | "ldursb"
                | "ldrsh"
                | "ldursh"
                | "ldrsw"
                | "ldursw"
                | "ldp"
                | "ldnp"
                | "stur"
                | "str"
                | "stp"
                | "strb"
                | "sturb"
                | "strh"
                | "sturh"
                | "csel"
                | "cset"
                | "csetm"
                | "cmp"
                | "fcmp"
                | "subs"
                | "adds"
                | "ands"
                | "tst"
                | "cmn"
                | "movk"
                | "sxtw"
                | "neg"
                | "mvn"
                | "sdiv"
                | "udiv"
                | "umulh"
                | "smulh"
                | "msub"
                | "madd"
                | "ubfiz"
                | "ret"
        )
    }

    /// An operand with its trailing shift or extend modifier applied.
    ///
    /// ARM64 lets the last source operand carry `lsl`/`lsr`/`asr`/`ror` or an
    /// extend, and an extend may carry a shift amount of its own. Rendering the
    /// operand alone with the modifier as a trailing comment reads as an
    /// unmodified value: `cmp x3, x0, asr #1` became `a == b` where the truth is
    /// `a == (b >> 1)`, and that is a condition, so the structurer sees it too.
    /// `lsr` is Dart's `>>>`, because `>>` is arithmetic.
    fn shifted_operand_expr(&self, ops: &[String], index: usize) -> String {
        let base = self.operand_expr(&ops[index]);
        let Some(modifier) = ops.get(index + 1) else {
            return base;
        };
        let modifier = modifier.trim().to_ascii_lowercase();
        let (kind, amount) = match modifier.split_once('#') {
            Some((kind, amount)) => (kind.trim(), Some(amount.trim().to_string())),
            None => (modifier.as_str(), None),
        };
        // An extend narrows first, then shifts. Dropping the shift amount would
        // render a scaled index as unscaled, which is a wrong value rather than
        // a missing one: `sxtw #3` scales by the machine word.
        let extended = match kind {
            "sxtb" => Some(format!("signExtend({base}, 8)")),
            "sxth" => Some(format!("signExtend({base}, 16)")),
            "sxtw" => Some(format!("signExtend({base}, 32)")),
            "sxtx" | "uxtx" => Some(base.clone()),
            "uxtb" => Some(format!("({base} & 0xff)")),
            "uxth" => Some(format!("({base} & 0xffff)")),
            "uxtw" => Some(format!("({base} & 0xffffffff)")),
            _ => None,
        };
        if let Some(extended) = extended {
            return match amount.as_deref() {
                Some(shift) if shift != "0" => simplify_bin_expr(extended, "<<", shift.to_string()),
                _ => extended,
            };
        }
        match (kind, amount) {
            // Through the simplifier, so a shifted literal folds instead of
            // needing a recogniser of its own downstream.
            ("lsl", Some(n)) => simplify_bin_expr(base, "<<", n),
            ("lsr", Some(n)) => format!("({base} >>> {n})"),
            ("asr", Some(n)) => format!("({base} >> {n})"),
            ("ror", Some(n)) => format!("rotateRight({base}, {n})"),
            // Not a modifier this understands. Returning the bare operand would
            // claim it does nothing, so report what was seen.
            _ => format!("{base} /* {modifier} */"),
        }
    }

    /// Track the base a pre- or post-indexed access writes back.
    ///
    /// The writeback leaves the base holding the old base plus the displacement,
    /// which is exactly what an `add`/`sub` on that register would have left, so
    /// it is bound in the same value form: after `stp x29, x30, [x15, #-0x10]!`
    /// x15 reads `(sp - 0x10)`, the same value `sub x15, x15, #0x10` binds.
    /// x15 is SPREG, so dropping the binding instead would lose the slot name
    /// of every later access through a written-back base.
    ///
    /// Which address the access itself reads differs by form - pre-indexed reads
    /// `base + displacement`, post-indexed the old base - and that is already in
    /// the operand text the caller rendered before calling here, so only the
    /// writeback is this function's business.
    ///
    /// A base with no binding keeps none. The writeback moves a value this lifter
    /// cannot follow, so `regN` is the truth and `base + displacement` would be a
    /// fabricated one. An immediate the parse cannot resolve drops the binding for
    /// the same reason: the base demonstrably changed, to an unknown value.
    fn apply_index_writeback(&mut self, ops: &[String]) {
        let Some((base, displacement)) = index_writeback(ops) else {
            return;
        };
        let Some(displacement) = displacement else {
            self.state.reg_values.remove(&base);
            return;
        };
        let Some(current) = self.state.reg_values.get(&base).cloned() else {
            return;
        };
        // `checked_abs` rather than a sign test on `-displacement`: the negation
        // of `i64::MIN` is not a displacement this can render.
        let Some(magnitude) = displacement.checked_abs() else {
            self.state.reg_values.remove(&base);
            return;
        };
        let op = if displacement < 0 { "-" } else { "+" };
        let value = simplify_bin_expr(current, op, fmt_int(magnitude));
        self.state.reg_values.insert(base, value);
    }

    /// One store line, shared by `str` and by each half of `stp`.
    ///
    /// `extra_offset` is the displacement past the one the operand carries: a
    /// pair store writes its second register one register width further along the
    /// same base, which is this function twice rather than a second store printer.
    fn emit_store(
        &mut self,
        src: &str,
        mem: &str,
        extra_offset: i64,
        site: StoreSite<'_>,
        indent: usize,
    ) {
        let mut frame_slot = false;
        let target = if let Some(target) = self.indexed_expr(mem) {
            target
        } else {
            let Some((base, off)) = parse_mem_operand(mem) else {
                return;
            };
            let off = off + extra_offset;
            frame_slot = base == "x29";
            if frame_slot {
                self.locals
                    .get(&off)
                    .cloned()
                    .unwrap_or_else(|| local_name(off))
            } else {
                let base_expr = self.capped_reg_value(&base).unwrap_or(base);
                Self::field_expr(&base_expr, off)
            }
        };
        let rhs = self.operand_expr(src);
        // The stored register holds exactly what the slot now does, so naming the
        // slot needs no saved value. Not for a field, which a later store may
        // reach through another expression, nor for a `w` store, which keeps only
        // the low half.
        let in_slot = canonical_reg(src).filter(|reg| {
            frame_slot
                && !is_w_register(src)
                && self
                    .state
                    .reg_values
                    .get(reg)
                    .is_some_and(|value| mentions_place(value, &target))
        });
        if let Some(reg) = &in_slot {
            self.state.reg_values.remove(reg);
        }
        self.save_values_read_from(&target, site, indent);
        self.update_selector_binding_from_assignment(&target, &rhs);
        self.push_line(indent, &format!("{} = {};", target, rhs));
        if let Some(reg) = in_slot {
            self.state.reg_values.insert(reg, target);
        }
    }

    /// Detach the state from `target`'s text, which names another value once the
    /// store about to be rendered has run.
    ///
    /// The old value is kept in a `tN` only when something still reads it, since a
    /// `tN` nothing reads is noise. Otherwise the bindings are dropped.
    ///
    /// Places are compared as text, so one object reached through two different
    /// expressions is not recognised as the same place.
    fn save_values_read_from(&mut self, target: &str, site: StoreSite<'_>, indent: usize) {
        let target = Self::clean_expr(target.to_string());
        let stale: Vec<String> = self
            .state
            .reg_values
            .iter()
            .filter(|(_, value)| mentions_place(value, &target))
            .map(|(reg, _)| reg.clone())
            .collect();
        let stale_cmp = self
            .state
            .last_cmp
            .take_if(|cmp| mentions_place(&cmp.lhs, &target) || mentions_place(&cmp.rhs, &target));
        self.state
            .call_clobbers
            .retain(|_, clobber| !mentions_place(&clobber.value, &target));
        self.state
            .spilled
            .retain(|_, value| !mentions_place(value, &target));
        self.state
            .outgoing
            .retain(|_, value| !mentions_place(value, &target));

        let still_read = (stale_cmp.is_some() && self.first_use_after(site, first_use_reads_flags))
            || stale
                .iter()
                .any(|reg| self.capped_reg_value(reg).is_some() && self.is_read_after(site, reg));
        if !still_read {
            for reg in stale {
                self.state.reg_values.remove(&reg);
            }
            return;
        }

        self.call_index += 1;
        let saved = format!("t{}", self.call_index);
        for reg in stale {
            if let Some(value) = self.state.reg_values.get_mut(&reg) {
                *value = Self::replace_identifier_token(value, &target, &saved);
            }
        }
        self.state.last_cmp = stale_cmp
            .map(|cmp| Comparison {
                lhs: Self::replace_identifier_token(&cmp.lhs, &target, &saved),
                rhs: Self::replace_identifier_token(&cmp.rhs, &target, &saved),
                kind: cmp.kind,
            })
            .or(self.state.last_cmp.take());
        self.push_line(indent, &format!("final {saved} = {target};"));
        if is_field_access(&target) {
            self.state.saved_fields.insert(saved);
        }
    }

    fn is_read_after(&self, site: StoreSite<'_>, reg: &str) -> bool {
        // A frame pointer popped from its slot goes back to x15, and neither is printed.
        if reg == "x29" {
            return false;
        }
        site.also_read.and_then(canonical_reg).as_deref() == Some(reg)
            || self.first_use_after(site, |instrs, from| self.first_use_reads(instrs, from, reg))
    }

    /// Whether some path from `site` reaches a read before a write. `first_use`
    /// answers for one block from the given index on, and `None` sends the search
    /// on to its successors.
    fn first_use_after(
        &self,
        site: StoreSite<'_>,
        first_use: impl Fn(&[LlirInstr], usize) -> Option<bool>,
    ) -> bool {
        if let Some(read) = first_use(&site.block.instrs, site.at + 1) {
            return read;
        }
        let mut seen: HashSet<usize> = HashSet::new();
        let mut pending = site.block.succs.clone();
        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }
            let Some(block) = self.block_by_id.get(&id) else {
                continue;
            };
            match first_use(&block.instrs, 0) {
                Some(true) => return true,
                Some(false) => {}
                None => pending.extend(&block.succs),
            }
        }
        false
    }

    /// Whether `reg` is read by `instrs[from..]` before it is written, or `None` when
    /// they do neither. A call reads every argument register, because `emit_call` renders any
    /// of them that is bound. A runtime stub gets no argument list, so it reads none.
    fn first_use_reads(&self, instrs: &[LlirInstr], from: usize, reg: &str) -> Option<bool> {
        for (at, ins) in instrs.iter().enumerate().skip(from) {
            let (mnemonic, ops) = instruction_parts(ins);
            let written = written_registers(&mnemonic, &ops);
            let read = match ins.op {
                IROp::RuntimeCheck | IROp::Trap => continue,
                IROp::Return => return Some(reg == self.result_register),
                IROp::Call if canonical_reg(&ins.target).as_deref() == Some(reg) => true,
                IROp::Call => {
                    if let Some(stub) = self.called_stub(&instrs[..at], &ins.target) {
                        if (stub.writes_result && reg == "x0")
                            || (!stub.preserves_registers && is_clobbered_by_call(reg))
                        {
                            return Some(false);
                        }
                        continue;
                    }
                    DART_ARGUMENT_REGISTERS.contains(&reg)
                }
                _ => reads_register(&mnemonic, &ops, reg),
            };
            if read {
                return Some(true);
            }
            if written.iter().any(|w| w == reg)
                || (ins.op == IROp::Call && is_clobbered_by_call(reg))
            {
                return Some(false);
            }
        }
        None
    }

    /// The runtime stub a call goes to. `before` is the block up to the call, where
    /// a register target is followed back to the pool slot it was loaded from.
    pub(super) fn called_stub(
        &self,
        before: &[LlirInstr],
        target: &str,
    ) -> Option<RuntimeStubEffect> {
        let mut target = normalize_target(target);
        if let Some(hex) = target.strip_prefix("0x") {
            let va = u64::from_str_radix(hex, 16).ok()?;
            return self.runtime_stubs.get(&va).copied();
        }
        for ins in before.iter().rev() {
            if ins.op == IROp::LoadPool {
                let ops = split_operands(&ins.src);
                if ops.first().and_then(|o| canonical_reg(o)).as_ref() == Some(&target) {
                    let (_, va) = self.resolve_indirect_target_symbol_call_name(&ins.target)?;
                    return self.runtime_stubs.get(&va).copied();
                }
                continue;
            }
            if ins.op == IROp::Call {
                return None;
            }
            let (mnemonic, ops) = split_instruction(&ins.src);
            if !written_registers(&mnemonic, &ops).contains(&target) {
                continue;
            }
            if !matches!(mnemonic.as_str(), "ldr" | "ldur") {
                return None;
            }
            target = canonical_reg(ops.get(1)?.trim_start_matches('[').split(',').next()?)?;
        }
        None
    }

    /// Keep the values a spill saves at its push and give them back at its pop.
    /// Whether that is all the instruction does.
    ///
    /// The push of an `x` register is still a store to show: a stub such as the
    /// number-aware `identical` reads its operands from the slots the caller then
    /// pops. A `q` register takes 16 bytes and a Dart argument slot 8, so that push
    /// is never an argument.
    fn lift_spill(&mut self, block: &BasicBlock, at: usize) -> bool {
        let spills = register_spills(&block.instrs);
        let Some(spill) = spills.iter().find(|s| s.push == at || s.pop == at) else {
            return false;
        };
        let (from, to) = if spill.push == at {
            (&self.state.reg_values, &mut self.state.spilled)
        } else {
            (&self.state.spilled, &mut self.state.reg_values)
        };
        for reg in &spill.registers {
            match from.get(reg) {
                Some(value) => to.insert(reg.clone(), value.clone()),
                None => to.remove(reg),
            };
        }
        spill.pop == at || spill.registers.iter().all(|reg| is_float_reg(reg))
    }

    /// Lift one non-terminator instruction, then retire any pre-call value it
    /// invalidated.
    ///
    /// The retirement is the point of the wrapper. A register a call dropped can
    /// be written again afterwards - `blr` then `eor x0, x1, #0x10` - and if the
    /// new write is one the lifter does not model, the register goes back to
    /// reading unresolved. It is unresolved for the *second* reason by then, so
    /// annotating it with the value the call took describes a binding two writes
    /// old. The value would be genuine and the claim about that read false,
    /// which is the failure this site exists to avoid.
    ///
    /// It runs after the body so an instruction that reads a register and writes
    /// it in one step - `eor x0, x0, #1` - still annotates its own read.
    /// `written_registers` is the same authority the join merge uses, so a write
    /// form cannot be modelled here and missed there.
    pub(super) fn apply_other_lift(&mut self, block: &BasicBlock, at: usize, indent: usize) {
        let ins_src = &block.instrs[at].src;
        self.apply_other_lift_body(block, at, indent);
        let (mnemonic, ops) = split_instruction(ins_src);
        if let Some(slot) = outgoing_slot(&mnemonic, &ops) {
            for (at, stored) in ops[..ops.len() - 1].iter().enumerate() {
                let value = self.operand_expr(stored);
                self.state.outgoing.insert(slot + 8 * at as i64, value);
            }
        }
        let written = written_registers(&mnemonic, &ops);
        for reg in &written {
            self.state.call_clobbers.remove(reg);
            if reg == "x15" {
                self.state.outgoing.clear();
            }
        }
        self.forget_values_naming(|reg| written.iter().any(|w| w == reg));
        let site = StoreSite {
            block,
            at,
            also_read: None,
        };
        for reg in written {
            self.print_long_value(&reg, site, indent);
        }
    }

    /// Give a value too long to inline a `tN` when something still reads the register, so that
    /// the computation is printed once instead of nowhere.
    fn print_long_value(&mut self, reg: &str, site: StoreSite<'_>, indent: usize) {
        let too_long = |value: &&String| Self::capped_expr(value).is_none();
        let Some(value) = self.state.reg_values.get(reg).filter(too_long) else {
            return;
        };
        let printed = self.annotate_pool_refs(&Self::clean_expr(value.clone()));
        if !self.is_read_after(site, reg) {
            return;
        }
        self.call_index += 1;
        let name = format!("t{}", self.call_index);
        self.push_line(indent, &format!("final {name} = {printed};"));
        self.state.reg_values.insert(reg.to_string(), name);
    }

    /// Drop the values of other registers that name a rewritten one, whose name now stands
    /// for what was just written to it.
    pub(super) fn forget_values_naming(&mut self, rewritten: impl Fn(&str) -> bool) {
        let names_one = |value: &str| {
            Self::code_identifiers(value).any(|(start, end)| {
                canonical_reg(&value[start..end]).is_some_and(|reg| rewritten(&reg))
            })
        };
        let state = &mut self.state;
        state
            .reg_values
            .retain(|reg, value| rewritten(reg) || !names_one(value));
        state.spilled.retain(|_, value| !names_one(value));
        state.outgoing.retain(|_, value| !names_one(value));
        state
            .call_clobbers
            .retain(|_, clobber| !names_one(&clobber.value));
        state
            .last_cmp
            .take_if(|cmp| names_one(&cmp.lhs) || names_one(&cmp.rhs));
    }

    /// An unmodelled instruction still writes its destination, and whatever the last
    /// modelled instruction left in `reg_values` would be rendered as that register's
    /// value at every later read. Dropping the binding degrades the read to a named
    /// register, which is the honest rendering for a value this lifter cannot follow.
    fn forget_writes(&mut self, mnemonic: &str, ops: &[String]) {
        for reg in written_registers(mnemonic, ops) {
            self.state.reg_values.remove(&reg);
        }
        // Same for the flags: an unmodelled flag writer leaves `last_cmp` describing
        // an older comparison, which every following condition would then claim as its
        // own.
        if writes_flags(mnemonic) {
            self.state.last_cmp = None;
        }
    }

    fn bind_or_forget(&mut self, value: Option<String>, mnemonic: &str, ops: &[String]) {
        match (value, ops.first().and_then(|o| canonical_reg(o))) {
            (Some(value), Some(dst)) => {
                self.state.reg_values.insert(dst, value);
            }
            _ => self.forget_writes(mnemonic, ops),
        }
    }

    /// The value a scalar floating-point instruction computes, or `None` for a form
    /// that is not modelled. Arithmetic is limited to doubles: the single-precision
    /// forms round their result, which `a + b` would not say.
    fn float_expr(&self, mnemonic: &str, ops: &[String]) -> Option<String> {
        let kinds: String = ops.iter().filter_map(|op| op.chars().next()).collect();
        let read = |at: usize| self.operand_expr(&ops[at]);
        Some(match (mnemonic, kinds.as_str()) {
            ("fmov", "d#") => fmt_double(ops[1].trim_start_matches('#').parse().ok()?),
            ("fmov", "dd") | ("fcvt", "ds") => read(1),
            ("fmov", "dx") if is_zero_reg(&ops[1]) => fmt_double(0.0),
            ("fmov", "dx") => format!("bitsToDouble({})", read(1)),
            ("fmov", "xd") => format!("doubleToBits({})", read(1)),
            ("fadd", "ddd") => format!("({} + {})", read(1), read(2)),
            ("fsub", "ddd") => format!("({} - {})", read(1), read(2)),
            ("fmul", "ddd") => format!("({} * {})", read(1), read(2)),
            ("fdiv", "ddd") => format!("({} / {})", read(1), read(2)),
            ("fneg", "dd") => match read(1) {
                value if value.starts_with('-') => format!("(-({value}))"),
                value => format!("(-{value})"),
            },
            ("fsqrt", "dd") => format!("sqrt({})", read(1)),
            ("fcvt", "sd") => format!("toFloat32({})", read(1)),
            ("scvtf", "dx") => format!("toDouble({})", read(1)),
            // An untagged Smi is already sign-extended from 32 bits.
            ("scvtf", "dw") => match read(1) {
                smi if smi.starts_with("smiUntag(") => format!("toDouble({smi})"),
                value => format!("toDouble(signExtend({value}, 32))"),
            },
            ("fcvtzs", "xd") => format!("truncateToInt({})", read(1)),
            ("fcvtms", "xd") => format!("floorToInt({})", read(1)),
            ("fcvtps", "xd") => format!("ceilToInt({})", read(1)),
            _ => return None,
        })
    }

    /// A pool load rebinds the register, so whatever a call took from it earlier no
    /// longer describes it.
    pub(super) fn lift_pool_load(&mut self, ins: &LlirInstr) {
        let ops = split_operands(&ins.src);
        let Some(dst) = ops.first().and_then(|o| canonical_reg(o)) else {
            return;
        };
        let value = if ins.target.is_empty() {
            "pool[?]".to_string()
        } else {
            self.pool_double(&ops[0], &ins.target)
                .unwrap_or_else(|| Self::clean_expr(ins.target.clone()))
        };
        self.state.call_clobbers.remove(&dst);
        self.state.reg_values.insert(dst.clone(), value);
        self.forget_values_naming(|reg| reg == dst);
    }

    /// The double an `Immediate` pool entry holds, when it is loaded into a `d` register.
    /// The entry does not say what its bits are, but that load does.
    fn pool_double(&self, dst: &str, target: &str) -> Option<String> {
        if !dst.starts_with('d') {
            return None;
        }
        let index = target
            .strip_prefix("pool[")?
            .strip_suffix(']')?
            .parse()
            .ok()?;
        self.pool_semantic_hints.get(&index)?.immediate_as_double()
    }

    fn apply_other_lift_body(&mut self, block: &BasicBlock, at: usize, indent: usize) {
        let ins_src = &block.instrs[at].src;
        let (mnemonic, ops) = split_instruction(ins_src);

        if ins_src.contains("[x15") && self.lift_spill(block, at) {
            self.apply_index_writeback(&ops);
            return;
        }

        match mnemonic.as_str() {
            _ if ops.iter().any(|op| is_vector_operand(op)) => {
                let whole = ops.iter().all(|op| op.ends_with(".16b"));
                let read = |op: &str| canonical_reg(op).map(|reg| self.lookup_reg(&reg));
                let value = match (mnemonic.as_str(), ops.as_slice()) {
                    ("mov", [_, src]) if whole => read(src),
                    ("eor", [_, a, b]) if whole && a == b => Some(fmt_double(0.0)),
                    ("mov", [dst, src]) if dst.starts_with('x') && src.ends_with(".d[0]") => {
                        read(src).map(|value| format!("doubleToBits({value})"))
                    }
                    _ => None,
                };
                self.bind_or_forget(value, &mnemonic, &ops);
            }
            "fmov" | "fadd" | "fsub" | "fmul" | "fdiv" | "fneg" | "fsqrt" | "scvtf" | "fcvt"
            | "fcvtzs" | "fcvtms" | "fcvtps" => {
                let value = self.float_expr(&mnemonic, &ops);
                self.bind_or_forget(value, &mnemonic, &ops);
            }
            "mov" if ops.len() >= 2 => {
                if let Some(dst) = canonical_reg(&ops[0]) {
                    let rhs = self.operand_expr(&ops[1]);
                    self.state.reg_values.insert(dst, rhs);
                }
            }
            // `movk` replaces one 16-bit lane and leaves the rest, which is why
            // this masks rather than ORs: `prior | (imm << s)` is only right when
            // the lane is already zero, and after `mov rd, #-1` it is not. A
            // wrong constant renders as a resolved literal.
            //
            // In the sampled binaries every site follows a `mov rd, #literal`,
            // so this is the second half of a constant materialisation and the
            // merge is exact.
            "movk" if ops.len() >= 2 => {
                if let Some(dst) = canonical_reg(&ops[0]) {
                    let shift = match ops.get(2) {
                        None => Some(0u32),
                        Some(op) => op
                            .trim()
                            .strip_prefix("lsl")
                            .and_then(|rest| rest.trim().strip_prefix('#'))
                            .and_then(|n| n.trim().parse::<u32>().ok())
                            // Only these four lanes exist; anything else is a
                            // misparse, and shifting by it would be nonsense.
                            .filter(|s| matches!(s, 0 | 16 | 32 | 48)),
                    };
                    let imm = parse_int(ops[1].trim().trim_start_matches('#'));
                    let prior = self
                        .state
                        .reg_values
                        .get(&dst)
                        .and_then(|v| parse_int(v))
                        .map(|v| v as u64);
                    match (prior, imm, shift) {
                        (Some(prior), Some(imm), Some(shift)) => {
                            let lane = 0xffffu64 << shift;
                            let mut merged = (prior & !lane) | (((imm as u64) & 0xffff) << shift);
                            // A write to a `w` register zero-extends.
                            if ops[0].trim().starts_with('w') {
                                merged &= 0xffff_ffff;
                            }
                            self.state.reg_values.insert(dst, fmt_int(merged as i64));
                        }
                        // An expression cannot have a lane replaced, so the
                        // binding is dropped rather than guessed at.
                        _ => {
                            self.state.reg_values.remove(&dst);
                        }
                    }
                }
            }
            // Exact single-instruction forms, each named for what it computes
            // rather than translated into Dart operators that would imply
            // semantics ARM64 does not have. `sdiv` truncates toward zero and
            // divides by zero to zero; `umulh` is the high half of an unsigned
            // product; `msub` is a fused multiply-subtract.
            "sxtw" | "neg" | "mvn" if ops.len() >= 2 => {
                if let Some(dst) = canonical_reg(&ops[0]) {
                    let src = self.shifted_operand_expr(&ops, 1);
                    let value = match mnemonic.as_str() {
                        "sxtw" => format!("signExtend({src}, 32)"),
                        // Bracketed for the same reason as the conditionals: a
                        // bare `-a + b` composed into a larger expression negates
                        // only the first term.
                        "neg" => format!("(-{src})"),
                        _ => format!("(~{src})"),
                    };
                    // A `w` form computes in 32 bits and zero-extends into the
                    // 64-bit register. For `and`/`orr`/`eor` of two 32-bit values
                    // the result already fits, and for `add`/`sub` the halves
                    // agree except on overflow, so neither needs saying. Negation
                    // and complement always differ: `~x` sets every high bit
                    // where the machine clears all of them. `sxtw` writes an `x`
                    // destination by definition, so it is never masked.
                    let value = if mnemonic != "sxtw" && is_w_register(&ops[0]) {
                        format!("(({value}) & 0xffffffff)")
                    } else {
                        value
                    };
                    self.state.reg_values.insert(dst, value);
                }
            }
            "sdiv" | "udiv" | "umulh" | "smulh" if ops.len() >= 3 => {
                if let Some(dst) = canonical_reg(&ops[0]) {
                    let a = self.operand_expr(&ops[1]);
                    let b = self.operand_expr(&ops[2]);
                    let name = match mnemonic.as_str() {
                        "sdiv" => "signedDivide",
                        "udiv" => "unsignedDivide",
                        "umulh" => "unsignedHighMultiply",
                        _ => "signedHighMultiply",
                    };
                    self.state
                        .reg_values
                        .insert(dst, format!("{name}({a}, {b})"));
                }
            }
            "msub" | "madd" if ops.len() >= 4 => {
                if let Some(dst) = canonical_reg(&ops[0]) {
                    let a = self.operand_expr(&ops[1]);
                    let b = self.operand_expr(&ops[2]);
                    let c = self.operand_expr(&ops[3]);
                    let op = if mnemonic == "msub" { "-" } else { "+" };
                    self.state
                        .reg_values
                        .insert(dst, format!("({c} {op} ({a} * {b}))"));
                }
            }
            "ubfiz" if ops.len() >= 4 => {
                if let Some(dst) = canonical_reg(&ops[0]) {
                    let src = self.operand_expr(&ops[1]);
                    let lsb = self.operand_expr(&ops[2]);
                    let width = self.operand_expr(&ops[3]);
                    self.state.reg_values.insert(
                        dst,
                        format!("unsignedBitFieldInsert({src}, {lsb}, {width})"),
                    );
                }
            }
            // Compressed-pointer decompression. These binaries use compressed
            // pointers: a reference field is a 32-bit offset from the heap base,
            // loaded with `ldur w`, and `x28` is HEAP_BITS, whose high half is
            // `heap_base >> 32` (`runtime/vm/constants_arm64.h`), so
            // `add rD, rS, x28, lsl #32` reconstructs the full pointer.
            //
            // The Dart-level value does not change, so the add is transparent
            // and the destination reads as whatever the compressed load read.
            // 65,759 and 103,731 sites, and 87% of every 32-bit load feeds one,
            // so rendering it as arithmetic put `+ (reg28 << 0x20)` inside a
            // quarter of all field reads.
            "add"
                if ops.len() == 4
                    && canonical_reg(&ops[2]).as_deref() == Some("x28")
                    && ops[3].trim().eq_ignore_ascii_case("lsl #32") =>
            {
                if let Some(dst) = canonical_reg(&ops[0]) {
                    let value = self.operand_expr(&ops[1]);
                    self.state.reg_values.insert(dst, value);
                }
            }
            // `kTrueOffsetFromNull` and `kFalseOffsetFromNull`
            // (`runtime/vm/pointer_tagging.h`): the two canonical bools sit at
            // fixed offsets from null, so Dart materialises them by adding to
            // NULL_REG.
            // Only these two offsets are defined bools. Any other displacement
            // off NULL_REG falls through to the arithmetic arm, where
            // `null + N` is a true statement about a canonical object near
            // null; dropping it would lose information rather than remove a
            // false claim.
            "add"
                if ops.len() == 3
                    && canonical_reg(&ops[1]).as_deref() == Some("x22")
                    && matches!(
                        ops[2].trim().trim_start_matches('#'),
                        "0x20" | "32" | "0x30" | "48"
                    ) =>
            {
                if let Some(dst) = canonical_reg(&ops[0]) {
                    let value = match ops[2].trim().trim_start_matches('#') {
                        "0x20" | "32" => "true",
                        _ => "false",
                    };
                    self.state.reg_values.insert(dst, value.to_string());
                }
            }
            // `BooleanNegateInstr` (`il_arm64.cc`) flips `kBoolValueMask`, so
            // this is `!x` whenever the operand is a bool. Only folded when the
            // operand is provably one: `TestIntInstr` on a tagged value can
            // also land on bit 4, so an arbitrary register is not enough.
            "eor"
                if ops.len() == 3
                    && matches!(ops[2].trim().trim_start_matches('#'), "0x10" | "16") =>
            {
                if let Some(dst) = canonical_reg(&ops[0]) {
                    let src = self.operand_expr(&ops[1]);
                    match src.as_str() {
                        "true" => self.state.reg_values.insert(dst, "false".to_string()),
                        "false" => self.state.reg_values.insert(dst, "true".to_string()),
                        _ => self.state.reg_values.remove(&dst),
                    };
                }
            }
            // `csel`/`cset`/`csetm`. Unmodelled before, so the destination kept
            // a stale value and a function returning `cond ? true : false`
            // emitted `return receiver;`. 2,708 csel sites, 85% of them with
            // both bools materialised into the arms, which is Dart turning a
            // comparison into a value.
            "csel" | "cset" | "csetm" if ops.len() >= 2 => {
                if let Some(dst) = canonical_reg(&ops[0]) {
                    let cond = ops[ops.len() - 1].trim().to_ascii_lowercase();
                    // Without a comparison in hand the condition cannot be
                    // named, and naming it wrongly is worse than the gap.
                    let named = self
                        .state
                        .last_cmp
                        .clone()
                        .and_then(|cmp| {
                            cond_from_cmp(&format!("b.{cond}"), &cmp).map(|taken| (cmp, taken))
                        })
                        .and_then(|(cmp, taken)| match mnemonic.as_str() {
                            // Every conditional value is bracketed. A bare
                            // ternary composes wrongly: `?:` binds looser than
                            // arithmetic, so `(c) ? 1 : 0 - 1` inside a mask read
                            // as `c ? 1 : ((0 - 1) & mask)`. 195 of 282 ternaries
                            // on one sample were composed into a larger
                            // expression, so most of them rendered a value the
                            // machine never computed.
                            "cset" => Some(format!("(({taken}) ? 1 : 0)")),
                            "csetm" => Some(format!("(({taken}) ? -1 : 0)")),
                            _ if ops.len() < 4 => None,
                            _ => {
                                let lhs = self.operand_expr(&ops[1]);
                                let rhs = self.operand_expr(&ops[2]);
                                // Operand order carries the polarity, so read
                                // which arm holds which bool rather than
                                // assuming a fixed one.
                                Some(match (lhs.as_str(), rhs.as_str()) {
                                    ("true", "false") => format!("({taken})"),
                                    ("false", "true") => match invert_cond(&cond)
                                        .and_then(|inv| cond_from_cmp(&format!("b.{inv}"), &cmp))
                                    {
                                        Some(not_taken) => format!("({not_taken})"),
                                        None => format!("(({taken}) ? false : true)"),
                                    },
                                    _ => format!("(({taken}) ? {lhs} : {rhs})"),
                                })
                            }
                        });
                    match named {
                        Some(value) => self.state.reg_values.insert(dst, value),
                        None => self.state.reg_values.remove(&dst),
                    };
                }
            }
            "add" | "sub" | "mul" | "and" | "orr" | "eor" if ops.len() >= 3 => {
                if let Some(dst) = canonical_reg(&ops[0]) {
                    let lhs = self.operand_expr(&ops[1]);
                    // The modifier is applied, not appended as a comment. Left as
                    // a comment the expression asserted `a | b` where the truth is
                    // `a | (b >>> 32)`: 5,938 and 8,055 sites. A literal shifted
                    // by a literal folds, so a shifted-immediate pool address
                    // takes the same shape as an unshifted one.
                    let rhs = self.shifted_operand_expr(&ops, 2);
                    let op = match mnemonic.as_str() {
                        "add" => "+",
                        "sub" => "-",
                        "mul" => "*",
                        "and" => "&",
                        "orr" => "|",
                        "eor" => "^",
                        _ => "?",
                    };
                    let expr = if mnemonic == "add" || mnemonic == "sub" {
                        simplify_bin_expr(lhs, op, rhs)
                    } else {
                        format!("({} {} {})", lhs, op, rhs)
                    };
                    self.state.reg_values.insert(dst, expr);
                }
            }
            "lsl" | "lsr" | "asr" if ops.len() >= 3 => {
                if let Some(dst) = canonical_reg(&ops[0]) {
                    let lhs = self.operand_expr(&ops[1]);
                    let rhs = self.operand_expr(&ops[2]);
                    // Dart's `>>` is arithmetic, so `lsr` needs `>>>`: on a
                    // negative value the two differ, and rendering a logical
                    // shift as an arithmetic one claims a result the machine
                    // never produced.
                    let op = match mnemonic.as_str() {
                        "lsl" => "<<",
                        "lsr" => ">>>",
                        "asr" => ">>",
                        _ => "?",
                    };
                    self.state
                        .reg_values
                        .insert(dst, format!("({} {} {})", lhs, op, rhs));
                }
            }
            "ubfx" if ops.len() >= 4 => {
                if let Some(dst) = canonical_reg(&ops[0]) {
                    let src = self.operand_expr(&ops[1]);
                    let lsb = self.operand_expr(&ops[2]);
                    let width = self.operand_expr(&ops[3]);
                    // A full-width extract from bit zero is a zero extension,
                    // which reads better as the mask it is. 6,289 sites.
                    let value = if parse_int(&lsb) == Some(0) && parse_int(&width) == Some(32) {
                        format!("({src} & 0xffffffff)")
                    } else {
                        format!("bitField({src}, {lsb}, {width})")
                    };
                    self.state.reg_values.insert(dst, value);
                }
            }
            // Signed field extract and its insert form.
            //
            // `SmiUntag` is `sbfm(dst, src, kSmiTagSize, kSmiBits + kSmiTagSize)`
            // (`compiler/assembler/assembler_arm64.h`), so it is the only
            // producer of a signed extract at bit 1 whose width is `kSmiBits+1`:
            // 31 under compressed pointers, 63 without. Both are accepted rather
            // than the 31 these two binaries happen to use, so the rule does not
            // encode a build configuration. 25,899 sites across both samples.
            //
            // The insert form at the same position is the tag: `BoxInteger32`
            // and `BoxInt64` (`compiler/backend/il_arm64.cc`) emit it and then
            // compare the input against the result shifted back, which is why
            // every one of the 8,262 sites is followed by exactly that compare.
            // Anything else keeps the generic name, because `sbfiz rd, rs, #l,
            // #w` sign-extends from bit `l + w`, not from `w`, and an arithmetic
            // rendering that gets that wrong reads as resolved.
            "sbfx" | "sbfiz" if ops.len() >= 4 => {
                if let Some(dst) = canonical_reg(&ops[0]) {
                    let src = self.operand_expr(&ops[1]);
                    let lsb = self.operand_expr(&ops[2]);
                    let width = self.operand_expr(&ops[3]);
                    let smi_position = parse_int(&lsb) == Some(1)
                        && matches!(parse_int(&width), Some(31) | Some(63));
                    let value = match (mnemonic.as_str(), smi_position) {
                        ("sbfx", true) => format!("smiUntag({src})"),
                        ("sbfx", false) => format!("signedBitField({src}, {lsb}, {width})"),
                        (_, true) => format!("smiTag({src})"),
                        _ => format!("signedBitFieldInsert({src}, {lsb}, {width})"),
                    };
                    self.state.reg_values.insert(dst, value);
                }
            }
            // Byte and half-word loads read the same field as `ldr`; the width
            // is part of the field's type, not of the address. The `s` forms
            // sign-extend, which changes the value, so they say so.
            "ldur" | "ldr" | "ldrb" | "ldurb" | "ldrh" | "ldurh" | "ldrsb" | "ldursb" | "ldrsh"
            | "ldursh" | "ldrsw" | "ldursw"
                if ops.len() >= 2 =>
            {
                if let Some(dst) = canonical_reg(&ops[0]) {
                    let rhs = self.operand_expr(&ops[1]);
                    let value = match mnemonic.as_str() {
                        "ldrsb" | "ldursb" => format!("signExtend({rhs}, 8)"),
                        "ldrsh" | "ldursh" => format!("signExtend({rhs}, 16)"),
                        "ldrsw" | "ldursw" => format!("signExtend({rhs}, 32)"),
                        _ => rhs,
                    };
                    self.state.reg_values.insert(dst, value);
                }
                self.apply_index_writeback(&ops);
            }
            // Load-pair reads two consecutive registers' worth, so the second
            // destination is one register width further along: 8 bytes for an
            // `x` pair, 4 for a `w` pair. The largest single unmodelled
            // mnemonic, 79,645 sites across both samples.
            "ldp" | "ldnp" if ops.len() >= 3 => {
                let stride = pair_stride(&ops[0]);
                let first = self.operand_expr(&ops[2]);
                if let Some(dst) = canonical_reg(&ops[0]) {
                    self.state.reg_values.insert(dst, first);
                }
                let second = parse_mem_operand(&ops[2]).map(|(base, off)| {
                    if base == "x29" {
                        self.locals
                            .get(&(off + stride))
                            .cloned()
                            .unwrap_or_else(|| local_name(off + stride))
                    } else {
                        let base_expr = self.capped_reg_value(&base).unwrap_or(base);
                        Self::clean_expr(Self::field_expr(&base_expr, off + stride))
                    }
                });
                if let Some(dst) = canonical_reg(&ops[1]) {
                    match second {
                        Some(value) => self.state.reg_values.insert(dst, value),
                        None => self.state.reg_values.remove(&dst),
                    };
                }
                self.apply_index_writeback(&ops);
            }
            "stur" | "str" | "strb" | "sturb" | "strh" | "sturh" if ops.len() >= 2 => {
                let site = StoreSite {
                    block,
                    at,
                    also_read: None,
                };
                self.emit_store(&ops[0], &ops[1], 0, site, indent);
                self.apply_index_writeback(&ops);
            }
            // A store pair is two stores: `stp x1, x2, [x15, #0x10]` writes x1
            // to `sp[0x10]` and x2 to the next register width along, which is
            // what two `str` lines over the same base say.
            //
            // The frame record is exempt. `stp x29, x30, [x15, #-0x10]!` saves
            // the caller's frame pointer and link register as prologue
            // bookkeeping, not as Dart state, and `ldp`'s matching pop is not
            // emitted either. Its writeback still moves x15, so an access after
            // it names the slot it reaches rather than `reg15`.
            "stp" if ops.len() >= 3 => {
                if !is_frame_record_push(&ops) {
                    let stride = pair_stride(&ops[0]);
                    let site = StoreSite {
                        block,
                        at,
                        also_read: None,
                    };
                    let first = StoreSite {
                        also_read: Some(&ops[1]),
                        ..site
                    };
                    self.emit_store(&ops[0], &ops[2], 0, first, indent);
                    self.emit_store(&ops[1], &ops[2], stride, site, indent);
                }
                self.apply_index_writeback(&ops);
            }
            // Every instruction that sets NZCV has to land here. Otherwise a
            // `b.<cc>` or `csel` after it renders the *previous* comparison as
            // its condition, and conditions are what the structurer branches
            // on.
            "cmp" | "fcmp" if ops.len() >= 2 => {
                let lhs = self.operand_expr(&ops[0]);
                let rhs = self.shifted_operand_expr(&ops, 1);
                let kind = if mnemonic == "fcmp" {
                    ComparisonKind::Floats
                } else {
                    ComparisonKind::Integers
                };
                self.state.last_cmp = Some(Comparison { lhs, rhs, kind });
            }
            // `subs` sets the same flags as `cmp` on the same operands, and
            // also keeps the difference.
            "subs" if ops.len() >= 3 => {
                let lhs = self.operand_expr(&ops[1]);
                let rhs = self.shifted_operand_expr(&ops, 2);
                if let Some(dst) = canonical_reg(&ops[0]) {
                    let value = simplify_bin_expr(lhs.clone(), "-", rhs.clone());
                    self.state.reg_values.insert(dst, value);
                }
                self.state.last_cmp = Some(Comparison {
                    lhs,
                    rhs,
                    kind: ComparisonKind::Integers,
                });
            }
            // `cmp` takes no negative immediate: `cmp x0, #-1` is encoded as
            // `cmn x0, #1`. Adding zero is not a comparison with zero, because
            // it leaves the carry clear.
            "cmn" if ops.len() >= 2 => {
                let lhs = self.operand_expr(&ops[0]);
                let added = self.shifted_operand_expr(&ops, 1);
                let compared = parse_expr_int(&added)
                    .filter(|n| *n != 0)
                    .and_then(i64::checked_neg);
                self.state.last_cmp = Some(match compared {
                    Some(n) => Comparison {
                        lhs,
                        rhs: fmt_int(n),
                        kind: ComparisonKind::Integers,
                    },
                    None => Comparison {
                        lhs: format!("({lhs} + {added})"),
                        rhs: "0".to_string(),
                        kind: ComparisonKind::ResultWithZero,
                    },
                });
            }
            // Mask tests. `tst` discards the result, `ands` keeps it, and both
            // compare it against zero: `tst x0, #1` is the Smi tag check. The
            // three-operand forms write a destination as well, so they must not
            // be flags-only: that would leave the stale value the fallback arm
            // exists to drop.
            "tst" if ops.len() >= 2 => {
                let a = self.operand_expr(&ops[0]);
                // `StoreBarrier` (`compiler/assembler/assembler_arm64.cc`) ends
                // its check with `tst(scratch, HEAP_BITS LSR #32)`, whose high
                // half is the write-barrier mask. HEAP_BITS is reserved, so a
                // test against that half is the barrier check by construction
                // and nothing else produces it. Naming the predicate leaves the
                // operand visible while saying what the condition decides.
                let barrier = canonical_reg(&ops[1]).as_deref() == Some("x28")
                    && ops
                        .get(2)
                        .is_some_and(|m| m.trim().eq_ignore_ascii_case("lsr #32"));
                let lhs = if barrier {
                    format!("needsWriteBarrier({a})")
                } else {
                    let b = self.shifted_operand_expr(&ops, 1);
                    format!("({a} & {b})")
                };
                self.state.last_cmp = Some(Comparison {
                    lhs,
                    rhs: "0".to_string(),
                    kind: ComparisonKind::ResultWithZero,
                });
            }
            "ands" | "adds" if ops.len() >= 3 => {
                let a = self.operand_expr(&ops[1]);
                let b = self.shifted_operand_expr(&ops, 2);
                // Same rendering as the non-flag form of each: the computation
                // does not change because flags were set.
                let combined = if mnemonic == "ands" {
                    format!("({a} & {b})")
                } else {
                    simplify_bin_expr(a, "+", b)
                };
                if let Some(dst) = canonical_reg(&ops[0]) {
                    self.state.reg_values.insert(dst, combined.clone());
                }
                self.state.last_cmp = Some(Comparison {
                    lhs: combined,
                    rhs: "0".to_string(),
                    kind: ComparisonKind::ResultWithZero,
                });
            }
            "ret" => {}
            _ => self.forget_writes(&mnemonic, &ops),
        }

        // A reserved register keeps its meaning even where AOT re-derives it.
        // HEAP_BITS is reloaded from THR inside 157 functions on one sample,
        // which would otherwise rebind `heapBits` to the reload expression and
        // lose the one thing known about the register.
        for reg in written_registers(&mnemonic, &ops) {
            if let Some(value) = pinned_value(&reg) {
                self.state.reg_values.insert(reg, value.to_string());
            }
        }
    }
}

/// Where a store is, for asking what is read after it.
#[derive(Clone, Copy)]
struct StoreSite<'b> {
    block: &'b BasicBlock,
    at: usize,
    /// The other half of a pair store, which is read after the first half is
    /// rendered although both belong to one instruction.
    also_read: Option<&'b str>,
}

/// `first_use_reads` for the flags, which no call preserves.
fn first_use_reads_flags(instrs: &[LlirInstr], from: usize) -> Option<bool> {
    for ins in &instrs[from..] {
        let (mnemonic, _) = split_instruction(&ins.src);
        if mnemonic.starts_with("b.")
            || mnemonic.starts_with("cs")
            || matches!(
                mnemonic.as_str(),
                "cinc" | "cinv" | "cneg" | "ccmp" | "ccmn" | "fcsel" | "fccmp"
            )
        {
            return Some(true);
        }
        if ins.op == IROp::Call || writes_flags(&mnemonic) {
            return Some(false);
        }
    }
    None
}

/// Registers pushed on `x15` and popped back by the same block, by instruction index.
struct RegisterSpill {
    push: usize,
    pop: usize,
    registers: Vec<String>,
}

/// The pushes of a block that a later pop undoes exactly: the same registers in the
/// same order, with nothing else touching `x15` in between except nested spills.
///
/// `w` registers are left out, because loading one back clears the upper half.
fn register_spills(instrs: &[LlirInstr]) -> Vec<RegisterSpill> {
    let mut spills = Vec::new();
    let mut open: Vec<(usize, Vec<String>, i64)> = Vec::new();
    for (at, ins) in instrs.iter().enumerate() {
        if ins.op != IROp::Other || !ins.src.contains("x15") {
            continue;
        }
        let (mnemonic, mut ops) = split_instruction(&ins.src);
        let displacement = match index_writeback(&ops) {
            Some((base, Some(displacement))) if base == "x15" => displacement,
            _ => {
                open.clear();
                continue;
            }
        };
        let full_width = |regs: &[String]| regs.iter().all(|r| r.starts_with(['x', 'q']));
        match mnemonic.as_str() {
            "str" | "stp" if displacement < 0 && !is_frame_record_push(&ops) => {
                ops.pop();
                if full_width(&ops) {
                    open.push((at, ops, displacement));
                } else {
                    open.clear();
                }
            }
            "ldr" | "ldp" if displacement > 0 => {
                ops.truncate(ops.len() - 2);
                match open.pop() {
                    Some((push, regs, pushed)) if regs == ops && pushed == -displacement => {
                        spills.push(RegisterSpill {
                            push,
                            pop: at,
                            registers: regs.iter().filter_map(|r| canonical_reg(r)).collect(),
                        });
                    }
                    _ => open.clear(),
                }
            }
            _ => open.clear(),
        }
    }
    spills
}

/// Whether a store pair is the frame record push, `stp x29, x30, [x15, #-0x10]!`.
///
/// This saves the caller's frame pointer and link register at the top of the new
/// frame, so both halves are prologue bookkeeping rather than Dart state: the
/// emitter names the frame through the stack pointer, and the matching `ldp` pop
/// is not emitted either. Emitting it would add two lines per function that no
/// reader can use.
///
/// The form is matched exactly, writeback included. All 29,045 sites on the
/// LocalSend 1.17.0 sample are this one instruction, and any other pair off x15
/// may store something a reader needs, so a wider match could drop a real store
/// silently.
fn is_frame_record_push(ops: &[String]) -> bool {
    let first = ops.first().and_then(|o| canonical_reg(o));
    let second = ops.get(1).and_then(|o| canonical_reg(o));
    let mem = ops.get(2).map(|o| o.trim()).unwrap_or_default();
    let Some(inside) = mem.strip_prefix('[').and_then(|m| m.strip_suffix("]!")) else {
        return false;
    };
    let Some((base, offset)) = inside.split_once(',') else {
        return false;
    };
    first.as_deref() == Some("x29")
        && second.as_deref() == Some("x30")
        && canonical_reg(base).as_deref() == Some("x15")
        && parse_int(offset) == Some(-0x10)
}
