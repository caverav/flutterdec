/// The one name of a machine register: `xN` for the integer views, `dN` for the
/// floating-point and vector ones, a lane or an arrangement included.
pub(super) fn canonical_reg(token: &str) -> Option<String> {
    let t = token.trim().trim_end_matches('!').to_ascii_lowercase();
    let mut chars = t.chars();
    let (name, number) = match chars.next()? {
        'x' | 'w' => ('x', chars.as_str()),
        'b' | 'h' | 's' | 'd' | 'q' => ('d', chars.as_str()),
        'v' => ('d', chars.as_str().split('.').next()?),
        _ => return None,
    };
    let is_number = !number.is_empty() && number.chars().all(|c| c.is_ascii_digit());
    (is_number && (name == 'x' || number.parse::<u8>().is_ok_and(|n| n < 32)))
        .then(|| format!("{name}{number}"))
}

/// Whether a register named by `canonical_reg` is a floating-point one.
pub(super) fn is_float_reg(reg: &str) -> bool {
    reg.starts_with('d')
}

/// Whether the operand is a vector register read or written by lanes, such as
/// `v0.16b` or `v1.d[0]`.
pub(super) fn is_vector_operand(token: &str) -> bool {
    token.contains('.') && canonical_reg(token).is_some()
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

/// Registers as bits: `x0` to `x30`, then `d0` to `d31`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct RegisterSet(u64);

impl RegisterSet {
    pub(super) const ALL: RegisterSet = RegisterSet(u64::MAX >> 1);
    pub(super) const NONE: RegisterSet = RegisterSet(0);
    pub(super) const FLOATS: RegisterSet = RegisterSet(Self::ALL.0 & !((1 << 31) - 1));

    fn bit(reg: &str) -> u64 {
        match (is_float_reg(reg), reg[1..].parse::<u32>()) {
            (true, Ok(number @ 0..=31)) => 1 << (31 + number),
            (false, Ok(number @ 0..=30)) => 1 << number,
            _ => 0,
        }
    }

    /// Of registers as `canonical_reg` names them.
    pub(super) fn of(regs: impl IntoIterator<Item = impl AsRef<str>>) -> Self {
        let bits = regs.into_iter().map(|reg| Self::bit(reg.as_ref()));
        RegisterSet(bits.fold(0, |set, bit| set | bit))
    }

    pub(super) fn clobbered_by_call() -> Self {
        Self::of(CALL_CLOBBERED_REGISTERS).with(Self::FLOATS)
    }

    pub(super) fn with(self, other: Self) -> Self {
        RegisterSet(self.0 | other.0)
    }

    pub(super) fn without(self, other: Self) -> Self {
        RegisterSet(self.0 & !other.0)
    }

    pub(super) fn and(self, other: Self) -> Self {
        RegisterSet(self.0 & other.0)
    }

    pub(super) fn contains(self, reg: &str) -> bool {
        self.0 & Self::bit(reg) != 0
    }

    pub(super) fn is_empty(self) -> bool {
        self == Self::NONE
    }

    pub(super) fn names(self) -> impl Iterator<Item = String> {
        (0..63)
            .filter(move |bit| self.0 >> bit & 1 == 1)
            .map(|bit| match bit {
                0..=30 => format!("x{bit}"),
                _ => format!("d{}", bit - 31),
            })
    }
}
