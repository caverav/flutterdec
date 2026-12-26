/// Frame slots the lifter can name, so every one of them gets a declaration.
///
/// This must cover exactly the mnemonics whose arms resolve an `x29`-relative
/// operand, or a slot gets referenced with no `var` line: `lib.rs` declares
/// only what this returns. `ldp` needs both of its slots, and its memory
/// operand is the third, not the second.
pub(super) fn collect_stack_offsets(ir: &FunctionIr) -> BTreeSet<i64> {
    let mut out = BTreeSet::new();

    for block in &ir.blocks {
        for ins in &block.instrs {
            let (mnemonic, ops) = split_instruction(&ins.src);
            let (mem_index, slots) = match mnemonic.as_str() {
                "ldur" | "ldr" | "ldrb" | "ldurb" | "ldrh" | "ldurh" | "ldrsb" | "ldursb"
                | "ldrsh" | "ldursh" | "ldrsw" | "ldursw" | "stur" | "str" | "strb" | "sturb"
                | "strh" | "sturh" => (1, 1),
                "ldp" | "ldnp" | "stp" => (2, 2),
                _ => continue,
            };
            if ops.len() <= mem_index {
                continue;
            }
            let Some((base, off)) = parse_mem_operand(&ops[mem_index]) else {
                continue;
            };
            if base != "x29" {
                continue;
            }
            let stride = pair_stride(&ops[0]);
            for slot in 0..slots {
                out.insert(off + stride * slot as i64);
            }
        }
    }

    out
}

/// Registers Dart AOT reserves whose value is the same at every point in a
/// function, and the value each holds.
///
/// `kReservedCpuRegisters` (`runtime/vm/constants_arm64.h`) excludes these from
/// `kDartAvailableCpuRegs`, so no Dart value is ever allocated to one. TMP,
/// TMP2, LR and CODE_REG are reserved too but hold no fixed value, so they are
/// deliberately absent: naming them would be a claim where `regN` is the truth.
///
/// SPREG is reserved but *not* invariant, so it is absent as well. 47,412
/// instructions across 5,149 functions on one sample write it, `sub x15, x15,
/// #N` to open a frame and `mov x15, x29` to close one. Pinning it rendered
/// `[x15, #8]` after a frame allocation as `sp[8]` when the address is
/// `sp - frame + 8`, which is a wrong address rather than a missing one.
///
/// AOT does re-derive HEAP_BITS inside a body, 639 instructions across 157
/// functions on one sample, restoring the same constant from THR. A write must
/// therefore not rebind these, which is why `apply_other_lift` re-asserts them.
pub(super) const PINNED_REGISTERS: &[(&str, &str)] = &[
    ("x21", "dispatchTable"),
    ("x22", "null"),
    ("x26", "thread"),
    ("x27", "pool"),
    ("x28", "heapBits"),
];

/// The fixed value a reserved register holds, if it is one.
pub(super) fn pinned_value(reg: &str) -> Option<&'static str> {
    PINNED_REGISTERS
        .iter()
        .find(|(name, _)| *name == reg)
        .map(|(_, value)| *value)
}

/// State that binds the reserved registers and nothing else.
pub(super) fn pinned_state() -> LiftState {
    let mut s = LiftState::default();
    for (reg, value) in PINNED_REGISTERS {
        s.reg_values
            .insert((*reg).to_string(), (*value).to_string());
    }
    s
}

/// What an exception handler finds in `kExceptionObjectReg` (R0) and
/// `kStackTraceObjectReg` (R1), `runtime/vm/constants_arm64.h`.
pub(super) const HANDLER_EXCEPTION: &str = "exception";
pub(super) const HANDLER_STACK_TRACE: &str = "stackTrace";

/// Opens the exception handlers listed after a structured body.
pub(super) const HANDLERS_HEADER: &str = "// exception handlers: blocks in address order";

/// Ends a block control does not leave: one that stops at a `brk`, or that
/// `prune_calls_that_never_return` cut after a call that does not come back.
pub(super) const NO_SUCCESSOR: &str = "// no successor: control does not continue below";

/// Registers a Dart call does not preserve.
///
/// `kDartVolatileCpuRegs` (`runtime/vm/constants_arm64.h`) is R0 through R14;
/// the assembler uses TMP and TMP2 at will, R18 is volatile off Fuchsia, and
/// the call itself writes LR. R19 through R28 are `kAbiPreservedCpuRegs` and
/// SPREG is preserved, so a binding for one of those survives a call.
pub(super) const CALL_CLOBBERED_REGISTERS: &[&str] = &[
    "x0", "x1", "x2", "x3", "x4", "x5", "x6", "x7", "x8", "x9", "x10", "x11", "x12", "x13", "x14",
    "x16", "x17", "x18", "x30",
];

/// Of those, the ones a stub that saves the registers may still change: it pushes
/// `AddAllNonReservedRegisters` (`runtime/vm/compiler/backend/locations.h`), and
/// `kReservedCpuRegisters` holds TMP, TMP2, R18 and LR.
pub(super) const STUB_SCRATCH_REGISTERS: &[&str] = &["x16", "x17", "x18", "x30"];

/// Whether an ordinary call may leave another value in `reg`. Dart code keeps no
/// floating-point register across a call.
pub(super) fn is_clobbered_by_call(reg: &str) -> bool {
    CALL_CLOBBERED_REGISTERS.contains(&reg) || is_float_reg(reg)
}

pub(super) fn init_state() -> LiftState {
    let mut s = LiftState::default();
    // Incoming arguments, in `DartCallingConvention` order. x0 is the return
    // register and x4 is `ARGS_DESC_REG`, so neither holds an argument:
    // seeding them as `arg0`/`arg4` made the emitter render the return slot as
    // `receiver`. Confirmed on 14,129 functions, where entry blocks read x1
    // before writing it in 55% of cases against 3.4% for x0.
    for (i, reg) in DART_ARGUMENT_REGISTERS.iter().enumerate() {
        s.reg_values.insert((*reg).to_string(), format!("arg{i}"));
    }
    s.reg_values.extend(pinned_state().reg_values);
    // SPREG on entry. Seeded but not pinned: the prologue's `sub x15, x15, #N`
    // must rebind it so slot addresses account for the frame, while the entry
    // value is what makes an unadjusted `[x15, #N]` read as `sp[N]`.
    s.reg_values.insert("x15".to_string(), "sp".to_string());
    s
}

pub(super) fn cond_from_cmp(branch: &str, cmp: &Comparison) -> Option<String> {
    // After an `fcmp` with a NaN operand these hold, and no Dart operator but `!=` does.
    if matches!(cmp.kind, ComparisonKind::Floats) {
        match branch {
            "b.lt" | "b.le" | "b.hi" | "b.hs" => {
                let opposite = invert_cond(branch.strip_prefix("b.")?)?;
                return cond_from_cmp(&format!("b.{opposite}"), cmp)
                    .map(|cond| format!("!({cond})"));
            }
            // V is set when the operands are unordered, that is, one is a NaN.
            "b.vs" => {
                let is_number = |operand: &str| operand.parse::<f64>().is_ok();
                return Some(if cmp.lhs == cmp.rhs || is_number(&cmp.rhs) {
                    format!("isNaN({})", cmp.lhs)
                } else if is_number(&cmp.lhs) {
                    format!("isNaN({})", cmp.rhs)
                } else {
                    format!("isNaN({}) || isNaN({})", cmp.lhs, cmp.rhs)
                });
            }
            "b.vc" => return cond_from_cmp("b.vs", cmp).map(|cond| format!("!({cond})")),
            _ => {}
        }
    }
    let (op, unsigned) = match branch {
        "b.eq" => ("==", None),
        "b.ne" => ("!=", None),
        "b.lt" => ("<", None),
        "b.le" => ("<=", None),
        "b.gt" => (">", None),
        "b.ge" => (">=", None),
        "b.hi" => (">", Some("unsignedGreater")),
        "b.ls" => ("<=", Some("unsignedLessOrEqual")),
        "b.lo" => ("<", Some("unsignedLess")),
        "b.hs" => (">=", Some("unsignedGreaterOrEqual")),
        _ => return None,
    };
    let Comparison { lhs, rhs, kind } = cmp;
    match (unsigned, kind) {
        (Some(name), ComparisonKind::Integers) => Some(format!("{name}({lhs}, {rhs})")),
        // These codes read the carry, which here does not order the result and zero.
        (Some(_), ComparisonKind::ResultWithZero) => None,
        _ => Some(format!("{lhs} {op} {rhs}")),
    }
}

/// The condition that holds exactly when `cond` does not, for reading a
/// `csel` whose arms are `false` then `true`. Only the codes Dart emits are
/// mapped; anything else has no inverse here and the caller keeps the
/// conditional form rather than guessing.
pub(super) fn invert_cond(cond: &str) -> Option<&'static str> {
    Some(match cond {
        "eq" => "ne",
        "ne" => "eq",
        "lt" => "ge",
        "ge" => "lt",
        "gt" => "le",
        "le" => "gt",
        "hi" => "ls",
        "ls" => "hi",
        "lo" => "hs",
        "hs" => "lo",
        _ => return None,
    })
}

/// Whether an instruction sets NZCV. Any of these leaves `last_cmp` stale, so
/// one that is not modelled must clear it: otherwise the next `b.<cc>` or
/// `csel` renders an older comparison as its own condition.
pub(super) fn writes_flags(mnemonic: &str) -> bool {
    matches!(
        mnemonic,
        "cmp"
            | "cmn"
            | "tst"
            | "ccmp"
            | "ccmn"
            | "fcmp"
            | "fcmpe"
            | "adds"
            | "subs"
            | "ands"
            | "bics"
            | "adcs"
            | "sbcs"
            | "negs"
            | "ngcs"
    )
}
