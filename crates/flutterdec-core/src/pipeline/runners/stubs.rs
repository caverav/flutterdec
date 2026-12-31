use flutterdec_adapter::model::{
    Code, CodeEntryPoint, CodeEntryPointKind, CodeId, CodeRange, Function, FunctionId,
    ProgramModel, Provenance,
};
use flutterdec_decompiler::RuntimeStubEffect;
use flutterdec_disasm_arm64::{code_bytes, FunctionDisassembly};
use flutterdec_ir::{FunctionIr, IROp};
use flutterdec_loader::identity::{PointerCompression, SnapshotIdentity};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::{
    decode_bl_target, decode_conditional_branch_target, ends_code, merge_symbol_name,
    SymbolMergeStats, SymbolNameQuality,
};

/// One vendored `Thread` slot: its displacement, the SDK stub it holds, and
/// whether control can come back from that stub.
struct StubSlot {
    offset: u64,
    name: &'static str,
    returns: bool,
    writes_result: bool,
    preserves_registers: bool,
}

/// Dart 3.5, product ARM64, compressed pointers.
///
/// `returns` is `allow_return` from `GenerateSharedStub`: `false` means the stub
/// raises and control never comes back. Corroborated in both sample binaries,
/// where every `false` row reaches `brk` before any `ret` and every `true` row
/// reaches `ret` first.
///
/// `writes_result` is `store_runtime_result_in_result_register`, defaulted false
/// by the SDK and set only for the mint allocator
/// (`stub_code_compiler_arm64.cc:1481,1501`). Separate from `returns`:
/// `stackOverflow` comes back but defines no value, so binding its result would
/// be as false as binding a throw. The type test does not define one either:
/// `TypeTestABI::kInstanceReg` is `R0` and sits in `kPreservedAbiRegisters`, so
/// x0 still holds the instance afterwards, and the answer goes to
/// `kSubtypeTestCacheResultReg` = `R7`, which is not preserved
/// (`constants_arm64.h:237-258`). Only `invokeDartCode` returns in `R0`.
///
/// `preserves_registers` marks the `GenerateSharedStub` family, which pushes and
/// pops `AddAllNonReservedRegisters` around the runtime call
/// (`stub_code_compiler_arm64.cc:300,309`; `locations.h:692-703`). Those calls
/// clobber no register, and the mint allocator writes its result into the *saved*
/// slot of `SharedSlowPathStubABI::kResultReg` = `R0`
/// (`stub_code_compiler_arm64.cc:326-331`; `constants_arm64.h:170-172`), so x0
/// alone changes. The two non-shared rows carry no such guarantee.
const STUB_SLOTS_3_5: &[StubSlot] = &[
    StubSlot {
        offset: 0xc8,
        name: "lateInitializationErrorSharedWithoutFpuRegs",
        returns: false,
        writes_result: false,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0xd0,
        name: "lateInitializationErrorSharedWithFpuRegs",
        returns: false,
        writes_result: false,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0xd8,
        name: "nullErrorSharedWithoutFpuRegs",
        returns: false,
        writes_result: false,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0xe0,
        name: "nullErrorSharedWithFpuRegs",
        returns: false,
        writes_result: false,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0xe8,
        name: "nullArgErrorSharedWithoutFpuRegs",
        returns: false,
        writes_result: false,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0xf0,
        name: "nullArgErrorSharedWithFpuRegs",
        returns: false,
        writes_result: false,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0xf8,
        name: "nullCastErrorSharedWithoutFpuRegs",
        returns: false,
        writes_result: false,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0x100,
        name: "nullCastErrorSharedWithFpuRegs",
        returns: false,
        writes_result: false,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0x108,
        name: "rangeErrorSharedWithoutFpuRegs",
        returns: false,
        writes_result: false,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0x110,
        name: "rangeErrorSharedWithFpuRegs",
        returns: false,
        writes_result: false,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0x118,
        name: "writeErrorSharedWithoutFpuRegs",
        returns: false,
        writes_result: false,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0x120,
        name: "writeErrorSharedWithFpuRegs",
        returns: false,
        writes_result: false,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0x128,
        name: "allocateMintWithFpuRegs",
        returns: true,
        writes_result: true,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0x130,
        name: "allocateMintWithoutFpuRegs",
        returns: true,
        writes_result: true,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0x178,
        name: "stackOverflowSharedWithoutFpuRegs",
        returns: true,
        writes_result: false,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0x180,
        name: "stackOverflowSharedWithFpuRegs",
        returns: true,
        writes_result: false,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0x1c8,
        name: "slowTypeTest",
        returns: true,
        writes_result: false,
        preserves_registers: false,
    },
];

/// Dart 3.11.1 and 3.12, product ARM64, compressed pointers.
///
/// `returns` is `allow_return` from `GenerateSharedStub`: `false` means the stub
/// raises and control never comes back. Corroborated in both sample binaries,
/// where every `false` row reaches `brk` before any `ret` and every `true` row
/// reaches `ret` first.
///
/// `writes_result` is `store_runtime_result_in_result_register`, defaulted false
/// by the SDK and set only for the mint allocator
/// (`stub_code_compiler_arm64.cc:1481,1501`). Separate from `returns`:
/// `stackOverflow` comes back but defines no value, so binding its result would
/// be as false as binding a throw. The type test does not define one either:
/// `TypeTestABI::kInstanceReg` is `R0` and sits in `kPreservedAbiRegisters`, so
/// x0 still holds the instance afterwards, and the answer goes to
/// `kSubtypeTestCacheResultReg` = `R7`, which is not preserved
/// (`constants_arm64.h:237-258`). Only `invokeDartCode` returns in `R0`.
///
/// `preserves_registers` marks the `GenerateSharedStub` family, which pushes and
/// pops `AddAllNonReservedRegisters` around the runtime call
/// (`stub_code_compiler_arm64.cc:300,309`; `locations.h:692-703`). Those calls
/// clobber no register, and the mint allocator writes its result into the *saved*
/// slot of `SharedSlowPathStubABI::kResultReg` = `R0`
/// (`stub_code_compiler_arm64.cc:326-331`; `constants_arm64.h:170-172`), so x0
/// alone changes. The two non-shared rows carry no such guarantee.
const STUB_SLOTS_3_12: &[StubSlot] = &[
    StubSlot {
        offset: 0xd0,
        name: "invokeDartCode",
        returns: true,
        writes_result: true,
        preserves_registers: false,
    },
    StubSlot {
        offset: 0xe8,
        name: "lateInitializationErrorSharedWithoutFpuRegs",
        returns: false,
        writes_result: false,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0xf0,
        name: "lateInitializationErrorSharedWithFpuRegs",
        returns: false,
        writes_result: false,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0xf8,
        name: "nullErrorSharedWithoutFpuRegs",
        returns: false,
        writes_result: false,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0x100,
        name: "nullErrorSharedWithFpuRegs",
        returns: false,
        writes_result: false,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0x108,
        name: "nullArgErrorSharedWithoutFpuRegs",
        returns: false,
        writes_result: false,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0x110,
        name: "nullArgErrorSharedWithFpuRegs",
        returns: false,
        writes_result: false,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0x118,
        name: "nullCastErrorSharedWithoutFpuRegs",
        returns: false,
        writes_result: false,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0x120,
        name: "nullCastErrorSharedWithFpuRegs",
        returns: false,
        writes_result: false,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0x128,
        name: "rangeErrorSharedWithoutFpuRegs",
        returns: false,
        writes_result: false,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0x130,
        name: "rangeErrorSharedWithFpuRegs",
        returns: false,
        writes_result: false,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0x138,
        name: "writeErrorSharedWithoutFpuRegs",
        returns: false,
        writes_result: false,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0x140,
        name: "writeErrorSharedWithFpuRegs",
        returns: false,
        writes_result: false,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0x148,
        name: "fieldAccessErrorSharedWithoutFpuRegs",
        returns: false,
        writes_result: false,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0x150,
        name: "fieldAccessErrorSharedWithFpuRegs",
        returns: false,
        writes_result: false,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0x158,
        name: "allocateMintWithFpuRegs",
        returns: true,
        writes_result: true,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0x160,
        name: "allocateMintWithoutFpuRegs",
        returns: true,
        writes_result: true,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0x190,
        name: "stackOverflowSharedWithoutFpuRegs",
        returns: true,
        writes_result: false,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0x198,
        name: "stackOverflowSharedWithFpuRegs",
        returns: true,
        writes_result: false,
        preserves_registers: true,
    },
    StubSlot {
        offset: 0x1d8,
        name: "slowTypeTest",
        returns: true,
        writes_result: false,
        preserves_registers: false,
    },
];

/// The Dart thread register on ARM64 AOT: `const Register THR = R26`
/// (`runtime/vm/constants_arm64.h`). Confirmed in the instruction stream, where
/// `x26` is the base of 2,971 of the sampled `ldr rD, [rN, #imm]` loads and the
/// next candidate is the frame pointer.
const THREAD_REGISTER: &str = "x26";

/// How far into a function the self-load may appear. `GenerateSharedStubGeneric`
/// emits it directly after the canonical register pushes
/// (`stub_code_compiler_arm64.cc:287-337`). Measured across both samples the
/// self-load sits at instruction 11 for the without-FPU variants, 21 or 22 and
/// 37 or 38 for the mint allocators, and 27 for the with-FPU ones, so a window
/// of 32 silently dropped `allocateMintWithFpuRegs` on every binary. The window
/// keeps an ordinary function that happens to load a stub slot deep in its body
/// from being named after it.
const PROLOGUE_WINDOW: usize = 48;

/// The code the byte recognisers read. `analysis_only` holds the code the selection
/// leaves out. The recognisers read it to identify callees and nothing else: a call
/// site inside it is not evidence.
#[derive(Clone, Copy)]
pub(super) struct DisasmView<'a> {
    pub(super) selection: &'a [FunctionDisassembly],
    pub(super) analysis_only: &'a [FunctionDisassembly],
}

impl<'a> DisasmView<'a> {
    pub(super) fn with_analysis_only(
        selection: &'a [FunctionDisassembly],
        analysis_only: &'a [FunctionDisassembly],
    ) -> Self {
        Self {
            selection,
            analysis_only,
        }
    }

    fn iter(&self) -> impl Iterator<Item = &'a FunctionDisassembly> {
        self.selection.iter().chain(self.analysis_only.iter())
    }
}

impl<'a> From<&'a [FunctionDisassembly]> for DisasmView<'a> {
    fn from(selection: &'a [FunctionDisassembly]) -> Self {
        Self::with_analysis_only(selection, &[])
    }
}

impl<'a> From<&'a Vec<FunctionDisassembly>> for DisasmView<'a> {
    fn from(selection: &'a Vec<FunctionDisassembly>) -> Self {
        Self::with_analysis_only(selection.as_slice(), &[])
    }
}

/// Names the shared stubs a binary calls, from each stub's own prologue.
///
/// A generic shared stub loads its own `Code` object out of a fixed `Thread`
/// slot before making its runtime call, so the callee identifies itself and no
/// inference from call frequency or address is involved.
///
/// The slot number means different things in different SDKs -- `0x100` is
/// `nullCastErrorSharedWithFpuRegs` in 3.5 and `nullErrorSharedWithFpuRegs` in
/// 3.12 -- so a wrong table yields a confidently wrong name rather than no
/// name. The snapshot hash, the pointer mode and the build mode must therefore
/// match a vendored table exactly, and there is no fallback to another table and
/// no nearest-offset match. An unknown hash names nothing.
///
/// Ordinary functions are not at risk of a false match: their prologue loads
/// the stack limit (`0x48` on 3.12, 1,537 of the sampled loads), which is a
/// thread field and not a member of the stub slot set.
pub(super) fn shared_stub_names<'a>(
    disasm: impl Into<DisasmView<'a>>,
    identity: &SnapshotIdentity,
) -> SharedStubNaming {
    let view: DisasmView<'a> = disasm.into();
    // The allocation pass runs first and is deliberately outside every gate
    // below. It needs no vendored slot table and no SDK version: `SizeTagBits`
    // occupies bits 8..11 and `ClassIdTag` the 20 above it in both 3.5 and 3.12
    // (`raw_object.h:258-303`), so the shift is not version-dependent. Gating it
    // with the shared-stub table would have discarded 1,059 and 1,353 exact names
    // on any binary where that table refuses -- which is not hypothetical, since
    // one model yields `no_stub_prologues` on a binary whose allocation stubs are
    // perfectly nameable.
    // Per-class allocation stubs identify their class exactly. The ARM64
    // generator materialises `MakeTagWordForNewSpaceObject(cid, instance_size)`
    // into a register before tail-calling the shared allocate entry
    // (`stub_code_compiler_arm64.cc:2389-2451`), and the tag's layout is fixed:
    // `SizeTagBits` occupies bits 8..11 and `ClassIdTag` the 20 bits above it
    // (`raw_object.h:258-303`), so the class id is `(tag >> 12) & 0xfffff`.
    //
    // Validated by the shift being wrong any other way: on the two samples all
    // 1,059 and 1,353 recognised stubs yield an id below 30,000 at shift 12,
    // against 17.7% and 21.1% at shift 8, and every stub yields a distinct id,
    // which is what per-class stubs must do.
    //
    // The id is not a name. Turning it into one needs the snapshot's class table
    // (`ClassTable::At(cid)`), which this pipeline does not read, so the number is
    // reported as a number.
    let mut names = HashMap::new();
    for f in view.iter() {
        if let Some(cid) = allocation_stub_class_id(f) {
            names.insert(f.entry_va, format!("allocateClassId{cid}"));
        }
    }
    let allocation_named = names.len();
    // Recognised by shape, so outside the table gate too.
    let wrappers = write_barrier_wrappers(view);
    for (va, name) in &wrappers.names {
        names.entry(*va).or_insert_with(|| name.clone());
    }
    let scanned = view.selection.len();
    let analysis_only_scanned = view.analysis_only.len();
    let Some(slots) = stub_slots(identity) else {
        return SharedStubNaming::partial(
            "unknown_key",
            scanned,
            analysis_only_scanned,
            names,
            allocation_named,
            &wrappers,
        );
    };
    let mut shared = 0usize;
    for f in view.iter() {
        if let Some(name) = prologue_stub_name(f, slots) {
            names.insert(f.entry_va, name.to_string());
            shared += 1;
        }
    }
    if shared == 0 {
        return SharedStubNaming::partial(
            "no_stub_prologues",
            scanned,
            analysis_only_scanned,
            names,
            allocation_named,
            &wrappers,
        );
    }
    // The header is not the only evidence of which table applies. Every
    // vendored table matches a different number of prologues in the same
    // binary, because the offsets moved, so the observed offset set fingerprints
    // the SDK independently: on the two samples the correct table matches 14
    // prologues and the other one 7 and 8. If the table the header's hash
    // selects is not the best-scoring one, the two disagree and naming tens of
    // thousands of call sites off the losing table would be a silent mislabel.
    // Refuse instead.
    if !is_best_scoring(view, slots) {
        names.retain(|va, _| {
            wrappers.names.contains_key(va) || allocation_stub_class_id_at(view, *va)
        });
        return SharedStubNaming::partial(
            "table_disagreement",
            scanned,
            analysis_only_scanned,
            names,
            allocation_named,
            &wrappers,
        );
    }
    let non_returning = view
        .iter()
        .filter(|f| {
            prologue_stub_slot(f, slots).is_some_and(|slot| !slot.returns)
                && names.contains_key(&f.entry_va)
        })
        .map(|f| f.entry_va)
        .collect();
    // A trampoline is included too, inheriting the slot it hands off to. Its
    // register effect *is* the wrapped stub's, since its whole body is the load
    // and the branch, and its inputs are that stub's ABI rather than
    // `DartCallingConvention`. Without an entry the 409 and 457 type-test
    // trampoline sites were modelled as Dart calls: bound, argument list
    // inferred, every volatile register dropped, all three wrong.
    //
    // `non_returning` deliberately stays keyed on `prologue_stub_slot`, which
    // requires the register save. A trampoline may guard its tail call -- one of
    // the two does, with `cmp w0, w22` -- so its own fall-through is real even
    // when the stub it wraps raises.
    let mut effects: HashMap<u64, RuntimeStubEffect> = view
        .iter()
        .filter(|f| names.contains_key(&f.entry_va))
        .filter_map(|f| {
            match prologue_stub_hit(f, slots) {
                Some((slot, _, _)) => Some((
                    f.entry_va,
                    RuntimeStubEffect {
                        writes_result: slot.writes_result,
                        preserves_registers: slot.preserves_registers,
                    },
                )),
                // An allocation stub returns the new object in R0. It is not a
                // `GenerateSharedStub`, so it carries no register-preservation
                // guarantee and the conservative clobber applies.
                None => allocation_stub_class_id(f).map(|_| {
                    (
                        f.entry_va,
                        RuntimeStubEffect {
                            writes_result: true,
                            preserves_registers: false,
                        },
                    )
                }),
            }
        })
        .collect();
    effects.extend(wrappers.effects());
    SharedStubNaming {
        names,
        non_returning,
        effects,
        status: "named",
        scanned,
        analysis_only_scanned,
        allocation_named,
        wrapper_named: wrappers.names.len(),
        external_quality: wrappers.names.keys().copied().collect(),
    }
}

/// Names plus why there are that many, so a zero is self-explaining in the
/// report rather than indistinguishable from a feature that never ran. The
/// count is sensitive to how much of the binary is in scope: too few stub
/// prologues and the tables cannot be separated, which reports as
/// `table_disagreement` rather than as silence.
pub(super) struct SharedStubNaming {
    pub(super) names: HashMap<u64, String>,
    /// Entry VAs of the named stubs that raise. `allow_return=false` in the SDK,
    /// so a call to one of these never comes back and the fall-through edge the
    /// disassembler recorded does not exist.
    pub(super) non_returning: HashSet<u64>,
    /// Every named stub, mapped to whether it defines a value in the result
    /// register. Presence also means the callee is a runtime stub, so the Dart
    /// argument convention does not describe its inputs.
    pub(super) effects: HashMap<u64, RuntimeStubEffect>,
    pub(super) status: &'static str,
    /// How many of the names came from the allocation pass, which is independent
    /// of the shared-stub table and its hash gate.
    pub(super) allocation_named: usize,
    /// How many of the names are write-barrier wrapper entries.
    pub(super) wrapper_named: usize,
    /// Addresses in `names` whose name is a shape identification rather than a
    /// read of the callee's own table slot, so it merges as `External` and can
    /// never outrank a name the model gave.
    pub(super) external_quality: HashSet<u64>,
    /// How many selection functions the scan looked at. Without it
    /// `no_stub_prologues` reads the same whether the binary has no stubs or the
    /// model's function table never covered the stub range -- the observed case,
    /// where one model listed 39,343 functions and none of them were the stubs
    /// while another listed 5,800 and named 14.
    pub(super) scanned: usize,
    /// How many analysis-only bodies were read on top of `scanned`. Never part
    /// of any per-function statistic.
    pub(super) analysis_only_scanned: usize,
}

impl SharedStubNaming {
    /// The shared-stub table did not apply, but the allocation pass does not
    /// depend on it, so its names survive. Their effects survive with them: an
    /// allocation stub returns the new object in `R0`. The wrapper entries keep
    /// their own effect.
    fn partial(
        status: &'static str,
        scanned: usize,
        analysis_only_scanned: usize,
        names: HashMap<u64, String>,
        allocation_named: usize,
        wrappers: &WriteBarrierWrappers,
    ) -> Self {
        let mut effects: HashMap<u64, RuntimeStubEffect> = names
            .keys()
            .map(|va| {
                (
                    *va,
                    RuntimeStubEffect {
                        writes_result: true,
                        preserves_registers: false,
                    },
                )
            })
            .collect();
        effects.extend(wrappers.effects());
        Self {
            names,
            non_returning: HashSet::new(),
            effects,
            status,
            scanned,
            analysis_only_scanned,
            allocation_named,
            wrapper_named: wrappers.names.len(),
            external_quality: wrappers.names.keys().copied().collect(),
        }
    }
}

/// Whether the function at `va` is a per-class allocation stub.
fn allocation_stub_class_id_at(view: DisasmView<'_>, va: u64) -> bool {
    view.iter()
        .find(|f| f.entry_va == va)
        .and_then(allocation_stub_class_id)
        .is_some()
}

/// Whether the header's table is the one the binary's own prologues support.
///
/// Each vendored table matches a different number of prologues, because the
/// offsets moved: on the two samples the correct table matches 14 and the other
/// 7 and 8. A table that matches strictly fewer is not this binary's.
///
/// A tie in *count* is not agreement. `0x100` is a member of both tables and
/// names `nullCastErrorSharedWithFpuRegs` on 3.5 but
/// `nullErrorSharedWithFpuRegs` on 3.12, so two tables can match the same
/// prologues and disagree on every name. On a tie the names themselves are
/// compared, and only an identical mapping is accepted.
fn is_best_scoring(view: DisasmView<'_>, slots: &'static [StubSlot]) -> bool {
    let names = |table: &'static [StubSlot]| {
        view.iter()
            .filter_map(|f| prologue_stub_name(f, table).map(|n| (f.entry_va, n)))
            .collect::<Vec<_>>()
    };
    let mine = names(slots);
    ALL_STUB_TABLES.iter().all(|table| {
        let other = names(table);
        other.len() < mine.len() || other == mine
    })
}

/// Every vendored table, for the cross-check above.
const ALL_STUB_TABLES: &[&[StubSlot]] = &[STUB_SLOTS_3_5, STUB_SLOTS_3_12];

/// The table for a binary, or `None` unless the header proves every fact the
/// rows depend on. Each table is keyed on the exact snapshot hash it was
/// corroborated against, because a `Thread` slot moves between SDK builds. The
/// rows are from the product ARM64 `DART_COMPRESSED_POINTERS` block, and the
/// hash says nothing about build mode or pointer width (the features string
/// does), so a non-product or uncompressed build has no table even on a known
/// hash.
fn stub_slots(identity: &SnapshotIdentity) -> Option<&'static [StubSlot]> {
    if identity.pointer_compression != PointerCompression::Compressed
        || !identity.features.has("product")
    {
        return None;
    }
    match identity.hash.as_deref()? {
        // LocalSend 1.17.0 and RustDesk 1.5.3.
        "80a49c7111088100a233b2ae788e1f48" => Some(STUB_SLOTS_3_5),
        // Dart 3.11.1: every row equals `AOT_Thread_*_stub_offset` in the SDK's
        // `runtime_offsets_extracted.h`.
        "78da37fed6bf1489361a312568249f3f" => Some(STUB_SLOTS_3_12),
        // Immich 3.1.0.
        "ace654289f5abc240509fc941453ebc5" => Some(STUB_SLOTS_3_12),
        _ => None,
    }
}

/// The stub slot this function loads from `THR` in its prologue, if any.
///
/// The load alone is not enough. A thunk that tail-calls a stub reads the same
/// slot -- `ldr x24, [x26, #0x1d8]; ldur x16, [x24, #7]; br x16` -- and naming
/// that thunk after the stub names a function after the one it calls. Two per
/// sample, and one of them guards the tail call with `cmp w0, w22`, so the name
/// would have hidden a null check. `GenerateSharedStubGeneric` always saves the
/// register set first, so the self-load must follow at least one push onto the
/// Dart stack. The thunks push nothing.
fn prologue_stub_name(f: &FunctionDisassembly, slots: &'static [StubSlot]) -> Option<String> {
    let (slot, index, saw_push) = prologue_stub_hit(f, slots)?;
    if saw_push {
        return Some(slot.name.to_string());
    }
    // No register save, so this is not the stub. It is still exactly derivable
    // when it hands straight off to the slot it read: the two per sample are
    // trampolines, and their own call sites -- 520 on LocalSend and 696 on
    // Immich -- would otherwise stay anonymous. `Thunk` says it wraps the stub
    // rather than being it, which matters because one of them guards the tail
    // call with `cmp w0, w22`.
    tail_calls_immediately(f, index).then(|| format!("{}Thunk", slot.name))
}

/// The slot a function is named from, if any: the slot, the instruction index of
/// the load, and whether a register save preceded it.
fn prologue_stub_hit(
    f: &FunctionDisassembly,
    slots: &'static [StubSlot],
) -> Option<(&'static StubSlot, usize, bool)> {
    let mut saw_push = false;
    for (index, ins) in f.instructions.iter().take(PROLOGUE_WINDOW).enumerate() {
        if is_dart_stack_push(ins) {
            saw_push = true;
            continue;
        }
        if !ins.mnemonic.eq_ignore_ascii_case("ldr") {
            continue;
        }
        let Some(offset) = thread_slot_offset(&ins.op_str) else {
            continue;
        };
        let Some(slot) = slots.iter().find(|s| s.offset == offset) else {
            continue;
        };
        return Some((slot, index, saw_push));
    }
    None
}

/// The slot a function *is*, ignoring trampolines: only a stub that saved the
/// register set identifies itself, and only that stub's `returns` flag describes
/// what a call to it does. A trampoline inherits nothing here on purpose -- it
/// may guard the tail call, so its own fall-through is real.
fn prologue_stub_slot(
    f: &FunctionDisassembly,
    slots: &'static [StubSlot],
) -> Option<&'static StubSlot> {
    match prologue_stub_hit(f, slots) {
        Some((slot, _, true)) => Some(slot),
        _ => None,
    }
}

/// Whether the function is a trampoline: the whole body after the slot load is
/// pulling the entry point out of the loaded `Code` and branching to it.
///
/// The measured sequence is `ldr x24, [x26, #slot]; ldur x16, [x24, #7];
/// br x16`, so both following instructions are required. `br` never returns,
/// which is what makes the thunk equivalent to the stub. An ordinary function
/// that calls a shared stub uses `blr` and carries on afterwards, so it is not a
/// trampoline and takes no name -- naming it would be the same false claim as
/// naming the thunk after the stub itself.
fn tail_calls_immediately(f: &FunctionDisassembly, load_index: usize) -> bool {
    let mut after = f.instructions.iter().skip(load_index + 1);
    let Some(entry_load) = after.next() else {
        return false;
    };
    let loads_entry_point = matches!(
        entry_load.mnemonic.to_ascii_lowercase().as_str(),
        "ldr" | "ldur"
    ) && entry_load.op_str.contains(", #7]");
    if !loads_entry_point {
        return false;
    }
    after
        .next()
        .is_some_and(|ins| ins.mnemonic.eq_ignore_ascii_case("br"))
}

/// A push onto the Dart stack: `str`/`stp` through the stack pointer with
/// writeback, as in `str x30, [x15, #-8]!`.
fn is_dart_stack_push(ins: &flutterdec_disasm_arm64::AsmInstruction) -> bool {
    if !ins.mnemonic.eq_ignore_ascii_case("str") && !ins.mnemonic.eq_ignore_ascii_case("stp") {
        return false;
    }
    ins.op_str.contains("[x15,") && ins.op_str.trim_end().ends_with("]!")
}

/// The displacement of a `ldr rD, [THR, #imm]`, or `None` for any other shape.
/// Pre- and post-indexed forms are excluded: they write the base back, so they
/// are not the stub's self-load.
fn thread_slot_offset(op_str: &str) -> Option<u64> {
    let (_, mem) = op_str.split_once('[')?;
    let (mem, rest) = mem.split_once(']')?;
    if rest.contains('!') {
        return None;
    }
    let (base, disp) = mem.split_once(',')?;
    if base.trim() != THREAD_REGISTER {
        return None;
    }
    let disp = disp.trim().trim_start_matches('#').trim();
    let hex = disp.strip_prefix("0x")?;
    u64::from_str_radix(hex, 16).ok()
}
/// The class id a per-class allocation stub allocates, from the tag word its
/// prologue materialises.
///
/// The shape is `mov rD, #lo` then `movk rD, #hi, lsl #16`, which is how the
/// assembler builds a 32-bit constant, and then the jump to the shared allocator.
/// Anything else is not this stub.
fn allocation_stub_class_id(f: &FunctionDisassembly) -> Option<u64> {
    let mut instrs = f.instructions.iter();
    let mov = instrs.next()?;
    let movk = instrs.next()?;
    if !mov.mnemonic.eq_ignore_ascii_case("mov") || !movk.mnemonic.eq_ignore_ascii_case("movk") {
        return None;
    }
    let dst = mov.op_str.split(',').next()?.trim();
    if movk.op_str.split(',').next()?.trim() != dst {
        return None;
    }
    // Only the `lsl #16` form composes a tag word; without the shift the second
    // write would replace the low lane rather than extend it.
    if !movk.op_str.contains("lsl #16") {
        return None;
    }
    // Any function can start with a 32-bit constant: a hash code over a 30 second
    // `Duration` starts with 30000000.
    if !jumps_to_shared_allocator(f) {
        return None;
    }
    let tag = immediate(&mov.op_str)? | (immediate(&movk.op_str)? << 16);
    let cid = (tag >> 12) & 0xf_ffff;
    // Class 0 is the illegal id and the tag would then encode nothing useful.
    (cid > 0).then_some(cid)
}

/// Whether `f` jumps to the shared allocator right after the tag word: `b` out of
/// its own body, or `ldr rN, [THR, #slot]; br rN`. Before the load, a class without
/// type arguments puts null in their register, `mov x1, x22`.
fn jumps_to_shared_allocator(f: &FunctionDisassembly) -> bool {
    let (load, jump) = match f.instructions.get(2..).unwrap_or_default() {
        [b, ..] if b.mnemonic == "b" => {
            return parse_target_va(&b.op_str)
                .is_some_and(|va| va.wrapping_sub(f.entry_va) >= f.size);
        }
        [null, load, jump, ..] if null.mnemonic == "mov" && null.op_str == "x1, x22" => {
            (load, jump)
        }
        [load, jump, ..] => (load, jump),
        _ => return false,
    };
    load.mnemonic == "ldr"
        && thread_slot_offset(&load.op_str).is_some()
        && jump.mnemonic == "br"
        && load.op_str.split(',').next() == Some(jump.op_str.as_str())
}

/// The first `#`-prefixed immediate in an operand list.
fn immediate(op_str: &str) -> Option<u64> {
    let rest = op_str.split('#').nth(1)?.trim();
    let token: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == 'x')
        .collect();
    match token.strip_prefix("0x") {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => token.parse().ok(),
    }
}

/// Instructions in one write-barrier wrapper entry, and so its size in words.
const WRITE_BARRIER_UNIT_LEN: usize = 8;

/// Write-barrier wrapper entries found by shape, keyed by entry address.
#[derive(Default)]
struct WriteBarrierWrappers {
    names: HashMap<u64, String>,
}

impl WriteBarrierWrappers {
    /// A wrapper restores every register it touches and returns nothing; the VM
    /// has one per register so that call sites need not spill around the barrier.
    fn effects(&self) -> impl Iterator<Item = (u64, RuntimeStubEffect)> + '_ {
        self.names.keys().map(|va| {
            (
                *va,
                RuntimeStubEffect {
                    writes_result: false,
                    preserves_registers: true,
                },
            )
        })
    }
}

/// Finds the per-register write-barrier wrappers (`WriteBarrierWrappers` in the
/// VM's stub table), one name per entry.
///
/// The stub is one code object of equal entries, one per allocatable register
/// (`GenerateWriteBarrierWrappersStub`). Each entry is exactly these eight
/// instructions, 0x20 bytes, measured on the LocalSend fixture (20 entries
/// from 0xd50244, `mov x1, xN` for N = 0..14, 19, 20, 23, 24, 25):
///
/// ```text
/// str x30, [x15, #-8]!      push LR on the Dart stack
/// str x1,  [x15, #-8]!      push the barrier's object register
/// mov x1,  xN               the object being stored into
/// ldr x30, [x26, #<off>]    the barrier's entry point, from the Thread
/// blr x30
/// ldr x1,  [x15], #8        pop
/// ldr x30, [x15], #8        pop
/// ret
/// ```
///
/// A body is accepted only if it is whole repetitions of that unit with the same
/// `<off>`, and N comes from each unit's own `mov`, never from its position. The
/// slot offset is not checked against an SDK table, so the names merge as
/// `External`.
fn write_barrier_wrappers(view: DisasmView<'_>) -> WriteBarrierWrappers {
    let mut out = WriteBarrierWrappers::default();
    for f in view.iter() {
        if let Some(entries) = write_barrier_wrapper_entries(f) {
            for (va, register) in entries {
                out.names
                    .insert(va, format!("writeBarrierWrapperX{register}"));
            }
        }
    }
    out
}

/// `(entry address, register)` per unit when the whole body is wrapper units.
fn write_barrier_wrapper_entries(f: &FunctionDisassembly) -> Option<Vec<(u64, u32)>> {
    let instrs = &f.instructions;
    let units = instrs.len() / WRITE_BARRIER_UNIT_LEN;
    if units == 0 || units * WRITE_BARRIER_UNIT_LEN != instrs.len() {
        return None;
    }
    // The decoder stops at a word it cannot read but keeps the record's size.
    if f.size != 4 * instrs.len() as u64
        || instrs
            .iter()
            .enumerate()
            .any(|(i, ins)| ins.va != f.entry_va + 4 * i as u64)
    {
        return None;
    }
    let mut offset: Option<u64> = None;
    let mut entries = Vec::with_capacity(units);
    for index in 0..units {
        let unit = &instrs[index * WRITE_BARRIER_UNIT_LEN..(index + 1) * WRITE_BARRIER_UNIT_LEN];
        let (register, unit_offset) = write_barrier_unit(unit)?;
        if *offset.get_or_insert(unit_offset) != unit_offset {
            return None;
        }
        entries.push((unit[0].va, register));
    }
    Some(entries)
}

/// Merges the names core derived from bytes, only where the model gave none: the
/// model read its name from the snapshot. Returns how many the model had already
/// named. Register effects are keyed by address and apply either way.
pub(super) fn merge_stub_names(
    naming: &SharedStubNaming,
    model_named: &HashSet<u64>,
    symbol_names: &mut HashMap<u64, String>,
    symbol_quality: &mut HashMap<u64, SymbolNameQuality>,
    stats: &mut SymbolMergeStats,
) -> usize {
    let mut already_named = 0;
    for (va, name) in &naming.names {
        if model_named.contains(va) {
            already_named += 1;
            continue;
        }
        let quality = if naming.external_quality.contains(va) {
            SymbolNameQuality::External
        } else {
            SymbolNameQuality::Exact
        };
        merge_symbol_name(
            symbol_names,
            symbol_quality,
            *va,
            name.clone(),
            Some(quality),
            stats,
        );
    }
    already_named
}

/// Raw words of the fixed instructions of a wrapper unit (little-endian
/// A64 encodings, read from the bytes, not from the disassembler's text).
const WB_PUSH_LR: u32 = 0xf81f_8dfe; // str x30, [x15, #-8]!
const WB_PUSH_X1: u32 = 0xf81f_8de1; // str x1, [x15, #-8]!
const WB_BLR_X30: u32 = 0xd63f_03c0; // blr x30
const WB_POP_X1: u32 = 0xf840_85e1; // ldr x1, [x15], #8
const WB_POP_LR: u32 = 0xf840_85fe; // ldr x30, [x15], #8
const WB_RET: u32 = 0xd65f_03c0; // ret
/// `mov x1, xN`, that is `orr x1, xzr, xN`, with N in bits 16..21.
const WB_MOV_X1_BASE: u32 = 0xaa00_03e1;
/// `ldr x30, [x26, #imm]` with an unsigned 12-bit scaled offset: base word, with
/// `imm12` in bits 10..22.
const WB_LDR_LR_THREAD_BASE: u32 = 0xf940_0000 | (26 << 5) | 30;

/// The register and thread-slot offset of one exact wrapper unit, from raw
/// words only.
fn write_barrier_unit(unit: &[flutterdec_disasm_arm64::AsmInstruction]) -> Option<(u32, u64)> {
    let w: Vec<u32> = unit.iter().map(|i| i.word).collect();
    if w[0] != WB_PUSH_LR
        || w[1] != WB_PUSH_X1
        || w[4] != WB_BLR_X30
        || w[5] != WB_POP_X1
        || w[6] != WB_POP_LR
        || w[7] != WB_RET
    {
        return None;
    }
    // Register field is bits 16..21; xzr (31) is not a register to name.
    if w[2] & !(0x1f << 16) != WB_MOV_X1_BASE {
        return None;
    }
    let register = (w[2] >> 16) & 0x1f;
    if register > 30 {
        return None;
    }
    if w[3] & !(0xfff << 10) != WB_LDR_LR_THREAD_BASE {
        return None;
    }
    let offset = u64::from((w[3] >> 10) & 0xfff) * 8;
    Some((register, offset))
}

/// The code the selection leaves out: the other records of the model, and what a direct call
/// or jump reaches in none of them, with a record of its own. A target counts anywhere
/// inside a record's range, because the write-barrier wrappers are one record entered at
/// interior addresses. Where records overlap, only the nearest start is tried.
pub(super) fn code_out_of_selection(
    selection: &[FunctionDisassembly],
    model: &ProgramModel,
    instr: &[u8],
    base_va: u64,
) -> (Vec<Function>, Vec<Code>) {
    let mut listed: Vec<(&Code, &Function)> = model
        .functions
        .iter()
        .filter_map(|f| Some((model.code(f.code_id)?, f)))
        .filter(|(code, _)| code.range.size >= 4)
        .collect();
    listed.sort_by_key(|(code, f)| (code.range.start_va, code.range.size, f.id));
    let last_id = listed
        .iter()
        .map(|(code, f)| code.id.0.max(f.id.0))
        .max()
        .unwrap_or(0);
    let mut unused_ids = (last_id..=u32::MAX).skip(1);
    let mut records: BTreeMap<u64, (Function, Code)> = listed
        .into_iter()
        .map(|(code, f)| (code.range.start_va, (f.clone(), code.clone())))
        .collect();
    let words = |code: &Code| {
        let bytes = code_bytes(code, instr, base_va).unwrap_or_default();
        let words = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|word| u32::from_le_bytes(*word));
        (code.range.start_va..).step_by(4).zip(words)
    };
    let targets_of = |code: &Code| words(code).filter_map(|(pc, word)| direct_target(pc, word));

    let mut targets: BTreeSet<u64> = records
        .values()
        .flat_map(|(_, code)| targets_of(code))
        .collect();
    while let Some(target) = targets.pop_first() {
        let nearest = records.range(..=target).next_back();
        if nearest.is_some_and(|(start, (_, code))| target - start < code.range.size) {
            continue;
        }
        let next = records
            .range(target..)
            .next()
            .map_or(u64::MAX, |(start, _)| *start);
        let Some(id) = unused_ids.next() else {
            break;
        };
        let mut code = Code {
            id: CodeId(id),
            range: CodeRange {
                start_va: target,
                size: next - target,
            },
            code_section_va: base_va,
            provenance: Provenance::Heuristic,
            entry_points: vec![CodeEntryPoint::new(target, CodeEntryPointKind::Entry)],
        };
        code.range.size = straight_code_size(words(&code), next);
        if code.range.size == 0 {
            continue;
        }
        targets.extend(targets_of(&code));
        let function = Function {
            id: FunctionId(id),
            name: None,
            owner: None,
            code_id: code.id,
        };
        records.insert(target, (function, code));
    }
    for selected in selection {
        records.remove(&selected.entry_va);
    }
    let (functions, mut codes): (Vec<Function>, Vec<Code>) = records.into_values().unzip();
    codes.sort_by_key(|code| code.id);
    (functions, codes)
}

/// Where a direct `b` or `bl` goes.
fn direct_target(pc: u64, word: u32) -> Option<u64> {
    const LINK: u32 = 1 << 31;
    decode_bl_target(pc, word | LINK)
}

/// The size of the code that starts at the first word and stays below `limit`: up to a word
/// control cannot get past, unless a branch before it does.
fn straight_code_size(words: impl Iterator<Item = (u64, u32)>, limit: u64) -> u64 {
    let mut size = 0;
    let mut furthest = 0;
    for (pc, word) in words {
        size += 4;
        let jump = direct_target(pc, word).filter(|_| ends_code(word));
        let branch = decode_conditional_branch_target(pc, word).or(jump);
        furthest = furthest.max(branch.filter(|target| *target < limit).unwrap_or(0));
        if ends_code(word) && furthest <= pc {
            break;
        }
    }
    size
}

/// How much unreachable code a prune removed, for the report.
#[derive(Debug, Default, Clone, Copy)]
pub(super) struct NoreturnPrune {
    pub(super) functions: usize,
    pub(super) blocks_cut: usize,
    pub(super) instructions_cut: usize,
}

/// Removes the control flow that follows a call which never returns.
///
/// The disassembler records a fall-through edge after every non-terminator, so a
/// call to a raising stub looks like it comes back. It does not, and the cost is
/// not cosmetic: on the samples 45.7% and 42.5% of functions contain such a
/// call, and 20.6% and 19.8% of all reachable blocks are only reachable through
/// one. The emitter was rendering them as live code -- binding the result of a
/// throw, reading that binding, returning it, and merging register state from a
/// path that cannot execute, which is the same impossible-output class as a field
/// read off `null`.
///
/// Blocks are deliberately NOT removed. `regions.rs` requires block ids to be
/// dense (`if b.id >= n { return None; }`) and `structured.rs` iterates
/// `0..blocks.len()` as ids, so dropping a block without renumbering would make
/// region recovery fail and push the function onto the very fallback emitter
/// this is meant to stop feeding. Cutting the edge is enough: both emitters walk
/// from the entry along successors, so an orphan is simply never visited, and
/// `Regions` recomputes reachability from what it is given.
pub(super) fn prune_calls_that_never_return(
    ir: &mut [FunctionIr],
    non_returning: &HashSet<u64>,
) -> NoreturnPrune {
    let mut stats = NoreturnPrune::default();
    if non_returning.is_empty() {
        return stats;
    }
    for f in ir {
        // Measured as reachable-before minus reachable-after. The IR already
        // contains blocks no path reaches, so counting every unreachable block
        // after the cut would credit this pass with them: on one sample that
        // reads 162,081 instead of the 13,696 it actually removes.
        let reachable_before = reachable_block_count(f);
        let mut cut_any = false;
        // Which blocks terminate, and after which instruction.
        let terminators: Vec<(usize, usize)> = f
            .blocks
            .iter()
            .filter_map(|b| {
                b.instrs
                    .iter()
                    .position(|ins| {
                        matches!(ins.op, IROp::Call)
                            && parse_target_va(&ins.target)
                                .is_some_and(|va| non_returning.contains(&va))
                    })
                    .map(|at| (b.id, at))
            })
            .collect();
        for (id, at) in terminators {
            let Some(index) = f.blocks.iter().position(|b| b.id == id) else {
                continue;
            };
            let dropped_succs = std::mem::take(&mut f.blocks[index].succs);
            let tail = f.blocks[index].instrs.len().saturating_sub(at + 1);
            f.blocks[index].instrs.truncate(at + 1);
            stats.instructions_cut += tail;
            if !dropped_succs.is_empty() || tail > 0 {
                cut_any = true;
            }
            // Keep `preds` consistent with `succs`: the IR artifact serializes
            // both, and a stale entry names an edge that no longer exists.
            for succ in dropped_succs {
                if let Some(sb) = f.blocks.iter_mut().find(|b| b.id == succ) {
                    sb.preds.retain(|p| *p != id);
                }
            }
        }
        if !cut_any {
            continue;
        }
        stats.functions += 1;
        stats.blocks_cut += reachable_before.saturating_sub(reachable_block_count(f));
    }
    stats
}

/// Callees the binary itself shows never return, so their calls can be cut
/// like those to a raising stub on an SDK with no vendored table.
///
/// A call site is evidence when nothing can follow it: the compiler put a `brk`
/// right after the `bl`, or the `bl` is the last instruction of its function.
/// The callee is accepted only if its own body agrees: it ends in `brk`, has no
/// `ret` and no `br`, and no direct branch in it leaves it -- the shape every
/// non-returning row of the vendored tables has. No path from its entry then
/// gets out except through a call that does not come back. A boundary guess
/// that merged two functions puts a `ret` in the body; one that cut a function
/// short leaves the branch to the rest pointing past the end. Either way the
/// callee is dropped rather than a call that returns being cut.
pub(super) fn non_returning_from_code<'a>(disasm: impl Into<DisasmView<'a>>) -> HashSet<u64> {
    let view: DisasmView<'a> = disasm.into();
    let by_entry: HashMap<u64, &FunctionDisassembly> =
        view.iter().map(|f| (f.entry_va, f)).collect();
    let mut candidates = HashSet::new();
    for f in view.selection {
        for (i, ins) in f.instructions.iter().enumerate() {
            if ins.mnemonic != "bl" {
                continue;
            }
            let nothing_follows = match f.instructions.get(i + 1) {
                Some(next) => next.mnemonic == "brk",
                None => true,
            };
            if !nothing_follows {
                continue;
            }
            if let Some(callee) = parse_target_va(&ins.op_str) {
                candidates.insert(callee);
            }
        }
    }
    candidates
        .into_iter()
        .filter(|va| {
            by_entry.get(va).is_some_and(|callee| {
                callee
                    .instructions
                    .last()
                    .is_some_and(|last| last.mnemonic == "brk")
                    && !callee
                        .instructions
                        .iter()
                        .any(|ins| ins.mnemonic == "ret" || ins.mnemonic == "br")
                    && !branches_out_of(callee)
            })
        })
        .collect()
}

/// Whether a direct branch in `f` targets an address outside its decoded
/// instructions. Past a final `brk`, code is reachable only through such a
/// branch, so a record with one was cut short -- a `bl` target inside the
/// function, or `MAX_CANDIDATE_SIZE` -- or it tail-calls out with `b`. Either way
/// its `ret` can lie past the end. A target that does not parse counts as leaving.
fn branches_out_of(f: &FunctionDisassembly) -> bool {
    let (Some(first), Some(last)) = (f.instructions.first(), f.instructions.last()) else {
        return true;
    };
    f.instructions.iter().any(|ins| {
        let m = ins.mnemonic.as_str();
        let direct =
            m == "b" || m.starts_with("b.") || matches!(m, "cbz" | "cbnz" | "tbz" | "tbnz");
        direct
            && ins
                .op_str
                .rsplit(',')
                .next()
                .and_then(parse_target_va)
                .is_none_or(|t| t < first.va || t > last.va)
    })
}

/// Blocks reachable from the entry along successor edges.
fn reachable_block_count(f: &FunctionIr) -> usize {
    let Some(entry) = f.blocks.first().map(|b| b.id) else {
        return 0;
    };
    let mut seen = HashSet::new();
    let mut stack = vec![entry];
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        if let Some(b) = f.blocks.iter().find(|b| b.id == id) {
            stack.extend(b.succs.iter().copied());
        }
    }
    seen.len()
}

/// The VA a `Call` target names, e.g. `"#0x17368d0"`.
fn parse_target_va(target: &str) -> Option<u64> {
    u64::from_str_radix(
        target.trim().trim_start_matches('#').strip_prefix("0x")?,
        16,
    )
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use flutterdec_disasm_arm64::AsmInstruction;
    use flutterdec_loader::identity::{SnapshotKind, TargetArch};

    pub(super) const HASH_3_5: &str = "80a49c7111088100a233b2ae788e1f48";
    pub(super) const HASH_3_11: &str = "78da37fed6bf1489361a312568249f3f";
    pub(super) const HASH_3_12: &str = "ace654289f5abc240509fc941453ebc5";
    pub(super) const RELEASE: &str = "product no-code_comments arm64 android compressed-pointers";

    /// The identity the loader reads from a header with `hash` and `features`.
    pub(super) fn header(hash: &str, features: &str) -> SnapshotIdentity {
        SnapshotIdentity::from_header(TargetArch::Arm64, hash, SnapshotKind::FullAot, features)
    }

    pub(super) fn ins(va: u64, mnemonic: &str, op_str: &str) -> AsmInstruction {
        AsmInstruction {
            va,
            word: 0,
            mnemonic: mnemonic.to_string(),
            op_str: op_str.to_string(),
            annotation: String::new(),
        }
    }

    /// A stub whose prologue pushes, then loads its own `Code` from `slot`.
    pub(super) fn stub(entry_va: u64, slot: u64) -> FunctionDisassembly {
        let mut instructions = vec![ins(entry_va, "str", "x30, [x15, #-8]!")];
        for i in 1..11 {
            instructions.push(ins(entry_va + i * 4, "stp", "x2, x3, [x15, #-0x10]!"));
        }
        instructions.push(ins(
            entry_va + 44,
            "ldr",
            &format!("x16, [x26, #{slot:#x}]"),
        ));
        FunctionDisassembly {
            function_id: entry_va,
            function_name: None,
            owner_class: None,
            entry_va,
            size: 48,
            instructions,
        }
    }

    /// An ordinary function: its prologue loads the stack limit, a thread field.
    fn ordinary(entry_va: u64) -> FunctionDisassembly {
        FunctionDisassembly {
            function_id: entry_va,
            function_name: None,
            owner_class: None,
            entry_va,
            size: 8,
            instructions: vec![
                ins(entry_va, "ldr", "x16, [x26, #0x48]"),
                ins(entry_va + 4, "cmp", "sp, x16"),
            ],
        }
    }

    /// All eleven slots present in both vendored tables disagree on the name --
    /// `0x118` is `nullCastErrorSharedWithoutFpuRegs` on 3.12 and
    /// `writeErrorSharedWithoutFpuRegs` on 3.5 -- so a version confusion
    /// mislabels every call site rather than some. Matching the wrong table must
    /// produce no name at all.
    ///
    /// The fixture mirrors a real binary: several slots that exist only in 3.12
    /// (`0x148`, `0x190`, `0x1d8`) so that table strictly out-scores the other,
    /// plus one shared slot to show which name wins. A binary with too few stubs
    /// to separate the tables names nothing, which is the conservative direction.
    #[test]
    fn a_version_mismatch_names_nothing_rather_than_naming_it_wrong() {
        let disasm = vec![
            stub(0x2000, 0x118),
            stub(0x2100, 0x148),
            stub(0x2200, 0x190),
            stub(0x2300, 0x1d8),
            ordinary(0x3000),
        ];

        // Control: the scan must actually see the stubs, so that the refusal
        // below is a refusal and not a selector that matches nothing.
        let right = shared_stub_names(&disasm, &header(HASH_3_12, RELEASE));
        assert_eq!(right.status, "named");
        assert_eq!(
            right.names.get(&0x2000).map(String::as_str),
            Some("nullCastErrorSharedWithoutFpuRegs"),
            "control failed: the prologue scan found no stub at all"
        );
        assert_eq!(
            right.names.get(&0x2200).map(String::as_str),
            Some("stackOverflowSharedWithoutFpuRegs"),
            "a 3.12-only slot must take its 3.12 name: {:?}",
            right.names
        );
        assert!(
            !right.names.contains_key(&0x3000),
            "an ordinary function's stack-limit load is not a stub slot: {:?}",
            right.names
        );

        // The 3.12 table matches four prologues here and the 3.5 table one, so
        // asking for 3.5 is contradicted by the binary's own offset set.
        let wrong = shared_stub_names(&disasm, &header(HASH_3_5, RELEASE));
        assert!(
            wrong.names.is_empty(),
            "a table the offsets contradict must not be used: {:?}",
            wrong.names
        );
        assert_eq!(wrong.status, "table_disagreement");
    }

    #[test]
    fn dart_3_11_1_names_its_stubs_and_knows_which_ones_raise() {
        let disasm = vec![
            stub(0x2000, 0x118),
            stub(0x2100, 0x148),
            stub(0x2200, 0x160),
        ];
        let named = shared_stub_names(&disasm, &header(HASH_3_11, RELEASE));
        assert_eq!(named.status, "named");
        assert_eq!(
            named.names.get(&0x2000).map(String::as_str),
            Some("nullCastErrorSharedWithoutFpuRegs")
        );
        assert_eq!(named.non_returning, HashSet::from([0x2000, 0x2100]));
        assert!(named.effects[&0x2200].writes_result);
        assert!(named.effects[&0x2200].preserves_registers);
    }

    /// The tie branch. One shared slot separates nothing: both tables match the
    /// single prologue, so the count is equal and only the names decide. They
    /// disagree at every shared slot, so neither version is trusted -- including
    /// the one the header actually reports.
    #[test]
    fn a_binary_too_small_to_separate_the_tables_names_nothing() {
        let disasm = vec![stub(0x2000, 0x118)];
        for hash in [HASH_3_12, HASH_3_5] {
            let named = shared_stub_names(&disasm, &header(hash, RELEASE));
            assert!(
                named.names.is_empty(),
                "{hash} cannot be confirmed by one shared slot: {:?}",
                named.names
            );
            assert_eq!(named.status, "table_disagreement");
        }
    }

    /// The vendored rows are from the product, compressed-pointer block of two
    /// exact snapshot hashes. Any other hash has none, even a neighbouring
    /// release's, and no case may fall back to a table.
    #[test]
    fn an_unknown_key_names_nothing() {
        let disasm = vec![
            stub(0x2000, 0x118),
            stub(0x2100, 0x148),
            stub(0x2200, 0x190),
            stub(0x2300, 0x1d8),
        ];
        assert_eq!(
            shared_stub_names(&disasm, &header(HASH_3_12, RELEASE)).status,
            "named",
            "control failed: the known key names nothing"
        );
        for identity in [
            header(HASH_3_12, "product arm64 android no-compressed-pointers"),
            header(HASH_3_12, "product arm64 android"),
            // Same hash, no `product`: not the block the rows came from.
            header(HASH_3_12, "release arm64 android compressed-pointers"),
            // A well-formed hash with no vendored table.
            header("41be3daaabd524b8aa7423bc24584957", RELEASE),
            SnapshotIdentity::without_header(TargetArch::Arm64, Some(HASH_3_12.to_string())),
        ] {
            let named = shared_stub_names(&disasm, &identity);
            assert!(
                named.names.is_empty(),
                "{identity:?} must name nothing, got {:?}",
                named.names
            );
            assert_eq!(named.status, "unknown_key");
        }
    }
}
#[cfg(test)]
mod window_tests {
    use super::tests::{header, ins, stub, HASH_3_12, RELEASE};
    use super::*;

    /// A stub whose self-load sits `depth` instructions in, after that many
    /// pushes.
    fn deep_stub(entry_va: u64, slot: u64, depth: usize) -> FunctionDisassembly {
        let mut instructions = Vec::with_capacity(depth + 1);
        for i in 0..depth {
            instructions.push(ins(
                entry_va + (i as u64) * 4,
                "stp",
                "x2, x3, [x15, #-0x10]!",
            ));
        }
        instructions.push(ins(
            entry_va + (depth as u64) * 4,
            "ldr",
            &format!("x16, [x26, #{slot:#x}]"),
        ));
        FunctionDisassembly {
            function_id: entry_va,
            function_name: None,
            owner_class: None,
            entry_va,
            size: (depth as u64 + 1) * 4,
            instructions,
        }
    }

    /// The mint allocators save the FPU set as well, which puts their self-load
    /// at instruction 37 on 3.5 and 38 on 3.12. A 32-instruction window dropped
    /// them from every binary and said nothing, because a stub that goes unnamed
    /// is indistinguishable from a stub that is not there.
    #[test]
    fn a_deep_prologue_is_still_inside_the_window() {
        let disasm = vec![
            deep_stub(0x5000, 0x158, 38),
            stub(0x2100, 0x148),
            stub(0x2200, 0x190),
            stub(0x2300, 0x1d8),
        ];
        let named = shared_stub_names(&disasm, &header(HASH_3_12, RELEASE));
        assert!(
            named.names.contains_key(&0x2200),
            "control failed: a shallow stub went unnamed: {:?}",
            named.names
        );
        assert_eq!(
            named.names.get(&0x5000).map(String::as_str),
            Some("allocateMintWithFpuRegs"),
            "the deepest measured self-load must be reachable: {:?}",
            named.names
        );
    }
}
#[cfg(test)]
mod trampoline_tests {
    use super::tests::{header, ins, stub, HASH_3_12, RELEASE};
    use super::*;

    fn body(
        entry_va: u64,
        instrs: Vec<flutterdec_disasm_arm64::AsmInstruction>,
    ) -> FunctionDisassembly {
        FunctionDisassembly {
            function_id: entry_va,
            function_name: None,
            owner_class: None,
            entry_va,
            size: (instrs.len() as u64) * 4,
            instructions: instrs,
        }
    }

    /// A trampoline reads the stub's `Code` from the slot, pulls the entry point
    /// out of it and branches. It never returns, so it is equivalent to the stub
    /// and its own call sites -- 520 on LocalSend, 696 on Immich -- deserve a
    /// name. `Thunk` keeps it distinct: one of the real ones guards the tail call
    /// with `cmp w0, w22`, so calling it the stub outright would hide a check.
    ///
    /// An ordinary caller uses `blr` and continues afterwards. Naming that after
    /// the stub it calls is the same false claim, so it stays anonymous.
    #[test]
    fn a_trampoline_is_named_for_what_it_wraps_but_a_caller_is_not() {
        let trampoline = body(
            0x4000,
            vec![
                ins(0x4000, "cmp", "w0, w22"),
                ins(0x4004, "b.eq", "#0x4014"),
                ins(0x4008, "ldr", "x24, [x26, #0x118]"),
                ins(0x400c, "ldur", "x16, [x24, #7]"),
                ins(0x4010, "br", "x16"),
            ],
        );
        let caller = body(
            0x6000,
            vec![
                ins(0x6000, "ldr", "x24, [x26, #0x118]"),
                ins(0x6004, "ldur", "x16, [x24, #7]"),
                ins(0x6008, "blr", "x16"),
                ins(0x600c, "ret", ""),
            ],
        );
        let disasm = vec![
            trampoline,
            caller,
            stub(0x2100, 0x148),
            stub(0x2200, 0x190),
            stub(0x2300, 0x1d8),
        ];
        let named = shared_stub_names(&disasm, &header(HASH_3_12, RELEASE));
        assert!(
            named.names.contains_key(&0x2200),
            "control failed: a real stub went unnamed: {:?}",
            named.names
        );
        assert_eq!(
            named.names.get(&0x4000).map(String::as_str),
            Some("nullCastErrorSharedWithoutFpuRegsThunk"),
            "a trampoline takes the wrapped name, marked: {:?}",
            named.names
        );
        assert!(
            !named.names.contains_key(&0x6000),
            "a `blr` caller is not a trampoline: {:?}",
            named.names
        );

        // The trampoline inherits the wrapped slot's call effects. Its body is
        // the load and the branch, so its register effect *is* that stub's, and
        // its inputs are that stub's ABI rather than `DartCallingConvention`.
        // Without an entry here it is modelled as a Dart call: result bound,
        // arguments inferred, every volatile register dropped.
        let thunk = named
            .effects
            .get(&0x4000)
            .copied()
            .expect("a trampoline needs the wrapped stub's effects");
        let wrapped = named
            .effects
            .get(&0x2200)
            .copied()
            .expect("control failed: the wrapped stub has no effects");
        assert_eq!(
            (thunk.writes_result, thunk.preserves_registers),
            (wrapped.writes_result, wrapped.preserves_registers),
            "a trampoline must inherit the slot it hands off to"
        );
        assert!(
            !named.effects.contains_key(&0x6000),
            "a `blr` caller is not a runtime stub and keeps the Dart-call model"
        );
    }
}

#[cfg(test)]
mod prune_tests {
    use super::*;
    use flutterdec_ir::{BasicBlock, LlirInstr};

    fn call(va: u64, target: &str) -> LlirInstr {
        LlirInstr {
            va,
            op: IROp::Call,
            src: format!("bl {target}"),
            target: target.to_string(),
        }
    }

    fn other(va: u64, src: &str) -> LlirInstr {
        LlirInstr {
            va,
            op: IROp::Other,
            src: src.to_string(),
            target: String::new(),
        }
    }

    fn blk(id: usize, start_va: u64, instrs: Vec<LlirInstr>, succs: Vec<usize>) -> BasicBlock {
        BasicBlock {
            id,
            start_va,
            instrs,
            succs,
            preds: Vec::new(),
        }
    }

    /// The fall-through after a raising stub is not real, and the instructions
    /// after the call in the same block are unreachable bytes of another slow
    /// path. Both go. What must NOT happen is a block being removed: `regions.rs`
    /// rejects a CFG whose ids are not dense, so dropping one would push the
    /// function onto the fallback emitter -- the opposite of the intent.
    #[test]
    fn a_call_that_never_returns_ends_its_block_without_renumbering() {
        let mut ir = vec![FunctionIr {
            function_id: 1,
            name: "sub_1000".to_string(),
            entry_va: 0x1000,
            blocks: vec![
                blk(0, 0x1000, vec![other(0x1000, "mov x0, x1")], vec![1]),
                blk(
                    1,
                    0x1004,
                    vec![
                        call(0x1004, "#0x9000"),
                        other(0x1008, "mov x2, x3"),
                        other(0x100c, "mov x4, x5"),
                    ],
                    vec![2],
                ),
                blk(2, 0x1010, vec![other(0x1010, "ret")], vec![]),
            ],
        }];
        for b in 0..ir[0].blocks.len() {
            let succs = ir[0].blocks[b].succs.clone();
            let id = ir[0].blocks[b].id;
            for s in succs {
                ir[0].blocks[s].preds.push(id);
            }
        }

        let stats = prune_calls_that_never_return(&mut ir, &HashSet::from([0x9000]));

        assert_eq!(stats.functions, 1);
        assert_eq!(stats.blocks_cut, 1, "block 2 becomes unreachable");
        assert_eq!(stats.instructions_cut, 2, "the two bytes after the throw");

        let blocks = &ir[0].blocks;
        assert_eq!(
            blocks.len(),
            3,
            "no block may be removed: ids must stay dense"
        );
        assert_eq!(
            blocks.iter().map(|b| b.id).collect::<Vec<_>>(),
            vec![0, 1, 2],
            "ids must stay dense"
        );
        assert!(blocks[1].succs.is_empty(), "the fall-through edge is fake");
        assert_eq!(blocks[1].instrs.len(), 1, "the call itself is kept");
        assert!(
            blocks[2].preds.is_empty(),
            "preds must not go stale: the IR artifact serializes it"
        );
    }

    /// A stub that returns keeps its fall-through. `stackOverflow` does work and
    /// comes back, and `allocateMint` produces a value, so the flag is per slot
    /// rather than per family.
    #[test]
    fn a_call_that_returns_keeps_its_edge() {
        let mut ir = vec![FunctionIr {
            function_id: 1,
            name: "sub_1000".to_string(),
            entry_va: 0x1000,
            blocks: vec![
                blk(0, 0x1000, vec![call(0x1000, "#0x8000")], vec![1]),
                blk(1, 0x1004, vec![other(0x1004, "ret")], vec![]),
            ],
        }];
        let stats = prune_calls_that_never_return(&mut ir, &HashSet::from([0x9000]));
        assert_eq!(stats.functions, 0);
        assert_eq!(
            ir[0].blocks[0].succs,
            vec![1],
            "a returning call falls through"
        );
    }

    /// Every row of both vendored tables must agree with the SDK's `allow_return`
    /// split. The seven error families raise; `stackOverflow`, `allocateMint`,
    /// `invokeDartCode` and `slowTypeTest` come back. Independently corroborated
    /// in both sample binaries: every non-returning stub reaches `brk` before any
    /// `ret`, and every returning one reaches `ret` first.
    #[test]
    fn the_tables_agree_with_the_sdk_allow_return_split() {
        let raises = [
            "nullError",
            "nullArgError",
            "nullCastError",
            "rangeError",
            "writeError",
            "fieldAccessError",
            "lateInitializationError",
        ];
        let mut checked = 0;
        for table in ALL_STUB_TABLES {
            for slot in *table {
                let should_raise = raises.iter().any(|r| slot.name.starts_with(r));
                assert_eq!(
                    slot.returns, !should_raise,
                    "{} returns={}",
                    slot.name, slot.returns
                );
                // `store_runtime_result_in_result_register` is set only for the
                // mint allocator among the shared stubs. The type test and the
                // Dart entry are not shared stubs and do produce a value.
                // Only these define a value in the result register. The type
                // test is deliberately excluded: `TypeTestABI::kInstanceReg` is
                // `R0` and preserved, so x0 still holds the instance, and the
                // answer lands in `R7` (`constants_arm64.h:237-258`).
                let defines_value =
                    slot.name.starts_with("allocateMint") || slot.name == "invokeDartCode";
                assert_eq!(
                    slot.writes_result, defines_value,
                    "{} writes_result={}",
                    slot.name, slot.writes_result
                );
                // A stub that raises defines nothing, so the two flags are never
                // both set: `ASSERT(!store_runtime_result || allow_return)`.
                assert!(
                    slot.returns || !slot.writes_result,
                    "{} claims to raise and to define a value",
                    slot.name
                );
                checked += 1;
            }
        }
        assert!(
            checked >= 30,
            "control failed: only {checked} slots checked"
        );
    }
}

#[cfg(test)]
mod allocation_tests {
    use super::tests::{header, ins, stub, HASH_3_12, RELEASE};
    use super::*;
    use flutterdec_loader::identity::TargetArch;

    /// A per-class allocation stub materialises
    /// `MakeTagWordForNewSpaceObject(cid, size)` before tail-calling the shared
    /// allocate entry, and the tag's layout is fixed: `SizeTagBits` at bits 8..11
    /// and `ClassIdTag` in the 20 above it, so the class id is
    /// `(tag >> 12) & 0xfffff`. Identical in 3.5 and 3.12, so this needs no
    /// hash gate -- and must not sit behind one.
    fn alloc_stub(entry_va: u64, cid: u64, size: u64) -> FunctionDisassembly {
        let tag = (cid << 12) | (size << 8) | 0b1_1100;
        let lo = tag & 0xffff;
        let hi = (tag >> 16) & 0xffff;
        FunctionDisassembly {
            function_id: entry_va,
            function_name: None,
            owner_class: None,
            entry_va,
            size: 12,
            instructions: vec![
                ins(entry_va, "mov", &format!("x2, #{lo:#x}")),
                ins(entry_va + 4, "movk", &format!("x2, #{hi:#x}, lsl #16")),
                ins(entry_va + 8, "b", "#0x9100"),
            ],
        }
    }

    /// What follows the tag word is what makes it one. The first three bodies are
    /// the shapes real stubs have; the others start with the same constant.
    #[test]
    fn a_constant_is_a_tag_word_only_before_the_jump_to_the_allocator() {
        let named = |body: &[(&str, &str)]| {
            let mut f = alloc_stub(0x7000, 8270, 6);
            f.instructions.truncate(2);
            for (va, (mnemonic, op_str)) in (0x7008..).step_by(4).zip(body) {
                f.instructions.push(ins(va, mnemonic, op_str));
            }
            let naming = shared_stub_names(&vec![f], &header(HASH_3_12, RELEASE));
            naming.names.contains_key(&0x7000)
        };
        let load = ("ldr", "x4, [x26, #0x230]");
        assert!(named(&[("b", "#0x9100")]));
        assert!(named(&[load, ("br", "x4")]));
        assert!(named(&[("mov", "x1, x22"), load, ("br", "x4")]));
        assert!(!named(&[("add", "x0, x0, x2"), ("ret", "")]));
        assert!(!named(&[load, ("blr", "x4")]));
        assert!(!named(&[load, ("br", "x5")]));
        assert!(!named(&[("ldr", "x4, [x27, #0x230]"), ("br", "x4")]));
        assert!(!named(&[("b", "#0x7008")]));
        assert!(!named(&[]));
    }

    #[test]
    fn an_allocation_stub_yields_its_class_id() {
        let disasm = vec![alloc_stub(0x7000, 8270, 6)];
        let named = shared_stub_names(&disasm, &header(HASH_3_12, RELEASE));
        assert_eq!(
            named.names.get(&0x7000).map(String::as_str),
            Some("allocateClassId8270"),
            "the class id comes out of the tag word: {:?}",
            named.names
        );
        let effect = named.effects.get(&0x7000).copied().expect("needs effects");
        assert!(
            effect.writes_result,
            "an allocation stub returns the new object in R0"
        );
        assert!(
            !effect.preserves_registers,
            "it is not a GenerateSharedStub and carries no preservation guarantee"
        );
    }

    /// The allocation pass must survive every shared-stub refusal, because it
    /// depends on neither the vendored slot table nor the SDK version. Gating it
    /// discarded 1,059 and 1,353 exact names on a binary whose shared-stub table
    /// did not apply.
    #[test]
    fn allocation_names_survive_a_shared_stub_refusal() {
        let disasm = vec![alloc_stub(0x7000, 8270, 6)];
        for (identity, expected) in [
            (header(HASH_3_12, RELEASE), "no_stub_prologues"),
            (
                header("0123456789abcdef0123456789abcdef", RELEASE),
                "unknown_key",
            ),
            (
                header(HASH_3_12, "product arm64 android no-compressed-pointers"),
                "unknown_key",
            ),
            (
                SnapshotIdentity::without_header(TargetArch::Arm64, None),
                "unknown_key",
            ),
        ] {
            let named = shared_stub_names(&disasm, &identity);
            assert_eq!(named.status, expected, "{identity:?}");
            assert_eq!(
                named.names.get(&0x7000).map(String::as_str),
                Some("allocateClassId8270"),
                "the allocation name must survive {expected}: {:?}",
                named.names
            );
            assert_eq!(named.allocation_named, 1, "reported separately");
        }
    }

    /// Only the shifted form composes a tag word. Without `lsl #16` the second
    /// write replaces the low lane instead of extending it, so the constant is
    /// not a tag and the function is not this stub.
    #[test]
    fn an_unshifted_pair_is_not_a_tag_word() {
        let mut disasm = vec![alloc_stub(0x7000, 8270, 6), stub(0x2200, 0x190)];
        disasm[0].instructions[1] = ins(0x7004, "movk", "x2, #0x2");
        let named = shared_stub_names(&disasm, &header(HASH_3_12, RELEASE));
        assert!(
            !named.names.contains_key(&0x7000),
            "an unshifted movk does not build a tag: {:?}",
            named.names
        );
    }
}

#[cfg(test)]
mod derived_noreturn_tests {
    use super::tests::ins;
    use super::*;
    use flutterdec_disasm_arm64::AsmInstruction;

    fn body(entry_va: u64, instrs: Vec<AsmInstruction>) -> FunctionDisassembly {
        FunctionDisassembly {
            function_id: entry_va,
            function_name: None,
            owner_class: None,
            entry_va,
            size: (instrs.len() as u64) * 4,
            instructions: instrs,
        }
    }

    /// A call site whose next instruction is `brk` says nothing follows it, and a
    /// callee that ends in `brk` with no `ret`, no `br` and no branch out agrees.
    /// Neither table is involved, which is the point: this works on any SDK.
    #[test]
    fn a_callee_ending_in_brk_with_no_return_is_derived() {
        let disasm = vec![
            body(
                0x1000,
                vec![ins(0x1000, "bl", "#0x2000"), ins(0x1004, "brk", "#0")],
            ),
            body(
                0x2000,
                vec![
                    ins(0x2000, "stp", "x29, x30, [sp, #-0x10]!"),
                    ins(0x2004, "bl", "#0x3000"),
                    ins(0x2008, "brk", "#0"),
                ],
            ),
        ];
        assert_eq!(non_returning_from_code(&disasm), HashSet::from([0x2000]));

        let bl_last = vec![
            body(
                0x1000,
                vec![ins(0x1000, "mov", "x0, x1"), ins(0x1004, "bl", "#0x2000")],
            ),
            disasm[1].clone(),
        ];
        assert_eq!(non_returning_from_code(&bl_last), HashSet::from([0x2000]));
    }

    /// The same call shape, on a callee whose body does not agree. One that ends
    /// in `ret` comes back. One that ends in `brk` but has a `ret` inside is a
    /// merged boundary: a wrong boundary guess must drop the callee, not cut a
    /// call that returns. One with a `br` tail-calls out instead of raising.
    #[test]
    fn a_callee_with_a_ret_is_never_derived() {
        let caller = || {
            body(
                0x1000,
                vec![ins(0x1000, "bl", "#0x2000"), ins(0x1004, "brk", "#0")],
            )
        };

        let ends_in_ret = vec![
            caller(),
            body(
                0x2000,
                vec![
                    ins(0x2000, "cbz", "x0, #0x2010"),
                    ins(0x2004, "brk", "#0"),
                    ins(0x2010, "ret", ""),
                ],
            ),
        ];
        assert!(non_returning_from_code(&ends_in_ret).is_empty());

        let boundary_merged = vec![
            caller(),
            body(
                0x2000,
                vec![
                    ins(0x2000, "cmp", "x0, #0"),
                    ins(0x2004, "b.ne", "#0x2010"),
                    ins(0x2008, "ret", ""),
                    ins(0x2010, "brk", "#0"),
                ],
            ),
        ];
        assert!(
            non_returning_from_code(&boundary_merged).is_empty(),
            "a ret in the body means the boundary guess is wrong"
        );

        let branches = vec![
            caller(),
            body(
                0x2000,
                vec![ins(0x2000, "br", "x16"), ins(0x2004, "brk", "#0")],
            ),
        ];
        assert!(non_returning_from_code(&branches).is_empty());

        // No ret, no br, no branch, but it falls off its end after a call.
        let falls_off = vec![
            caller(),
            body(
                0x2000,
                vec![
                    ins(0x2000, "stp", "x29, x30, [x15, #-0x10]!"),
                    ins(0x2004, "bl", "#0x3000"),
                ],
            ),
        ];
        assert!(non_returning_from_code(&falls_off).is_empty());
    }

    /// A record cut short ends on a mid-function `brk` with the `ret` past its
    /// end: core recovery starts a record at every `bl` target and caps it at
    /// `MAX_CANDIDATE_SIZE`. The branch to the rest leaves the record, as does a
    /// `b` tail call. A branch that stays inside disqualifies nothing.
    #[test]
    fn a_callee_that_branches_past_its_end_is_never_derived() {
        let caller = || {
            body(
                0x1000,
                vec![ins(0x1000, "bl", "#0x2000"), ins(0x1004, "brk", "#0")],
            )
        };
        let truncated = vec![
            caller(),
            body(
                0x2000,
                vec![
                    ins(0x2000, "cbnz", "x0, #0x2010"),
                    ins(0x2004, "bl", "#0x3000"),
                    ins(0x2008, "brk", "#0"),
                ],
            ),
        ];
        assert!(non_returning_from_code(&truncated).is_empty());

        let tail_call = vec![
            caller(),
            body(
                0x2000,
                vec![
                    ins(0x2000, "cbz", "x0, #0x2008"),
                    ins(0x2004, "b", "#0x5000"),
                    ins(0x2008, "brk", "#0"),
                ],
            ),
        ];
        assert!(non_returning_from_code(&tail_call).is_empty());

        let stays_inside = vec![
            caller(),
            body(
                0x2000,
                vec![
                    ins(0x2000, "b.eq", "#0x2008"),
                    ins(0x2004, "bl", "#0x3000"),
                    ins(0x2008, "brk", "#0"),
                ],
            ),
        ];
        assert_eq!(
            non_returning_from_code(&stays_inside),
            HashSet::from([0x2000])
        );
    }

    /// A call the caller continues after is no evidence: `mov` then `ret` means
    /// the compiler expected control back, whatever the callee ends in.
    #[test]
    fn a_call_that_something_follows_is_no_evidence() {
        let disasm = vec![
            body(
                0x1000,
                vec![
                    ins(0x1000, "bl", "#0x2000"),
                    ins(0x1004, "mov", "x0, x1"),
                    ins(0x1008, "ret", ""),
                ],
            ),
            body(
                0x2000,
                vec![
                    ins(0x2000, "stp", "x29, x30, [sp, #-0x10]!"),
                    ins(0x2004, "brk", "#0"),
                ],
            ),
        ];
        assert!(non_returning_from_code(&disasm).is_empty());
    }

    /// `bl #0x9000` after which a `brk` follows, but the model has no function
    /// entry there, so the body cannot corroborate the call site and the guess is
    /// dropped.
    #[test]
    fn an_unknown_callee_is_never_derived() {
        let disasm = vec![body(
            0x1000,
            vec![ins(0x1000, "bl", "#0x9000"), ins(0x1004, "brk", "#0")],
        )];
        assert!(non_returning_from_code(&disasm).is_empty());
    }
}

#[cfg(test)]
mod wrapper_tests {
    use super::super::fallback_tests::{bl, stream, NOP, RET};
    use super::super::runners_tests::{fun, ordinal_pool, test_model};
    use super::tests::{header, ins, stub, HASH_3_12, RELEASE};
    use super::*;
    use flutterdec_disasm_arm64::AsmInstruction;

    /// The thread slot the fixture's wrappers call through.
    const SLOT: u32 = 0x1f8;
    /// The register numbers of the fixture's 20 entries, in order.
    const FIXTURE_REGISTERS: [u32; 20] = [
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 19, 20, 23, 24, 25,
    ];

    fn word(va: u64, word: u32, mnemonic: &str, op_str: &str) -> AsmInstruction {
        AsmInstruction {
            va,
            word,
            mnemonic: mnemonic.to_string(),
            op_str: op_str.to_string(),
            annotation: String::new(),
        }
    }

    /// One unit with the fixture's real words. The text is whatever a
    /// disassembler might print; the recogniser must not read it.
    fn unit(va: u64, register: u32, slot: u32) -> Vec<AsmInstruction> {
        let ldr = 0xf940_0000 | ((slot / 8) << 10) | (26 << 5) | 30;
        vec![
            word(va, 0xf81f_8dfe, "str", "x30, [x15, #-8]!"),
            word(va + 4, 0xf81f_8de1, "str", "x1, [x15, #-8]!"),
            word(
                va + 8,
                0xaa00_03e1 | (register << 16),
                // Not `mov`: an `orr` with the zero register, spelled however.
                "orr",
                &format!("x1, xzr, x{register}"),
            ),
            word(va + 12, ldr, "ldr", &format!("x30, [x26, #{slot:#x}]")),
            word(va + 16, 0xd63f_03c0, "blr", "x30"),
            word(va + 20, 0xf840_85e1, "ldr", "x1, [x15], #8"),
            word(va + 24, 0xf840_85fe, "ldr", "x30, [x15], #8"),
            word(va + 28, 0xd65f_03c0, "ret", ""),
        ]
    }

    fn record(entry_va: u64, instructions: Vec<AsmInstruction>) -> FunctionDisassembly {
        FunctionDisassembly {
            function_id: entry_va,
            function_name: None,
            owner_class: None,
            entry_va,
            size: (instructions.len() * 4) as u64,
            instructions,
        }
    }

    /// The fixture's table: one record of 20 units from 0xd50244, 0x280 bytes.
    fn fixture_table() -> FunctionDisassembly {
        let mut instructions = Vec::new();
        for (i, r) in FIXTURE_REGISTERS.iter().enumerate() {
            instructions.extend(unit(0xd5_0244 + 0x20 * i as u64, *r, SLOT));
        }
        record(0xd5_0244, instructions)
    }

    fn names_of(naming: &SharedStubNaming) -> Vec<(u64, String)> {
        let mut v: Vec<_> = naming.names.iter().map(|(a, n)| (*a, n.clone())).collect();
        v.sort();
        v
    }

    #[test]
    fn every_entry_of_a_wrapper_table_is_named_from_its_own_register() {
        let naming = shared_stub_names(&vec![fixture_table()], &header(HASH_3_12, RELEASE));
        let got = names_of(&naming);
        assert_eq!(got.len(), 20);
        for (i, r) in FIXTURE_REGISTERS.iter().enumerate() {
            assert_eq!(
                got[i],
                (
                    0xd5_0244 + 0x20 * i as u64,
                    format!("writeBarrierWrapperX{r}")
                )
            );
        }
        // Names that the byte recognisers found, not read from a table slot.
        assert_eq!(naming.wrapper_named, 20);
        assert_eq!(naming.external_quality.len(), 20);
    }

    #[test]
    fn the_unit_for_register_one_is_named_from_its_words_not_its_text() {
        // `mov x1, x1` is `orr x1, xzr, x1`, word 0xaa0103e1.
        let naming = shared_stub_names(
            &vec![record(0xd5_0264, unit(0xd5_0264, 1, SLOT))],
            &header(HASH_3_12, RELEASE),
        );
        assert_eq!(
            names_of(&naming),
            vec![(0xd5_0264, "writeBarrierWrapperX1".to_string())]
        );
        assert_eq!(unit(0, 1, SLOT)[2].word, 0xaa01_03e1);
    }

    #[test]
    fn a_wrapper_entry_defines_no_result_and_preserves_registers() {
        let naming = shared_stub_names(&vec![fixture_table()], &header(HASH_3_12, RELEASE));
        let effect = naming.effects.get(&0xd5_0264).expect("interior entry");
        assert!(!effect.writes_result);
        assert!(effect.preserves_registers);
        assert!(naming.non_returning.is_empty());
    }

    #[test]
    fn wrappers_are_named_even_when_the_shared_stub_table_refuses() {
        // Unknown hash, so the table gate refuses; the wrappers need no table.
        let naming = shared_stub_names(
            &vec![fixture_table()],
            &header("0".repeat(32).as_str(), RELEASE),
        );
        assert_eq!(naming.status, "unknown_key");
        assert_eq!(naming.names.len(), 20);
        let effect = naming.effects.get(&0xd5_0284).unwrap();
        assert!(!effect.writes_result && effect.preserves_registers);
    }

    #[test]
    fn wrappers_survive_a_table_disagreement_and_an_allocation_name_keeps_its_effect() {
        let alloc = record(
            0x9000,
            vec![
                word(0x9000, 0, "mov", "x1, #0x1c4c"),
                word(0x9004, 0, "movk", "x1, #0x7, lsl #16"),
                word(0x9008, 0, "b", "#0x9100"),
            ],
        );
        let naming = shared_stub_names(
            &vec![fixture_table(), alloc, stub(0x2000, 0x118)],
            &header(HASH_3_12, RELEASE),
        );
        assert_eq!(naming.status, "table_disagreement");
        assert!(naming.names.contains_key(&0xd5_0264));
        let alloc_effect = naming.effects.get(&0x9000).expect("allocation stub");
        assert!(alloc_effect.writes_result);
        let wrapper_effect = naming.effects.get(&0xd5_0264).unwrap();
        assert!(!wrapper_effect.writes_result);
    }

    #[test]
    fn a_record_per_entry_is_named_the_same_way() {
        // The internal backend records each entry as its own function.
        let records: Vec<_> = (0..3u64)
            .map(|i| {
                record(
                    0xd5_0264 + 0x20 * i,
                    unit(0xd5_0264 + 0x20 * i, 2 + i as u32, SLOT),
                )
            })
            .collect();
        let naming = shared_stub_names(&records, &header(HASH_3_12, RELEASE));
        assert_eq!(
            names_of(&naming)
                .into_iter()
                .map(|(_, n)| n)
                .collect::<Vec<_>>(),
            vec![
                "writeBarrierWrapperX2",
                "writeBarrierWrapperX3",
                "writeBarrierWrapperX4"
            ]
        );
    }

    #[test]
    fn a_body_that_is_not_only_whole_units_names_nothing() {
        let named = |f: FunctionDisassembly| {
            shared_stub_names(&vec![f], &header(HASH_3_12, RELEASE))
                .names
                .len()
        };
        // Trailing junk after a good unit.
        let mut with_tail = unit(0x1000, 3, SLOT);
        with_tail.push(word(0x1020, 0xd503_201f, "nop", ""));
        assert_eq!(named(record(0x1000, with_tail)), 0);
        // A unit cut short.
        let mut short = unit(0x1000, 3, SLOT);
        short.pop();
        assert_eq!(named(record(0x1000, short)), 0);
        // A junk instruction between two good units.
        let mut interleaved = unit(0x1000, 3, SLOT);
        interleaved.extend(unit(0x1020, 4, SLOT));
        interleaved[8] = word(0x1020, 0xd503_201f, "nop", "");
        assert_eq!(named(record(0x1000, interleaved)), 0);
        // A good unit that is only the decoded part of a longer body.
        let mut undecoded_tail = record(0x1000, unit(0x1000, 3, SLOT));
        undecoded_tail.size = 0x28;
        assert_eq!(named(undecoded_tail), 0);
        // Two good units with a word missing between them.
        let mut gapped = unit(0x1000, 3, SLOT);
        gapped.extend(unit(0x1024, 4, SLOT));
        assert_eq!(named(record(0x1000, gapped)), 0);
        // A different thread offset in the second unit.
        let mut two_slots = unit(0x1000, 3, SLOT);
        two_slots.extend(unit(0x1020, 4, 0x200));
        assert_eq!(named(record(0x1000, two_slots)), 0);
        // A call through another register: not this stub.
        let mut other_call = unit(0x1000, 3, SLOT);
        other_call[4].word = 0xd63f_0200; // blr x16
        assert_eq!(named(record(0x1000, other_call)), 0);
        // A frame-setting prologue is an ordinary Dart function.
        let mut framed = unit(0x1000, 3, SLOT);
        framed[0].word = 0xa9bf_7bfd; // stp x29, x30, [sp, #-16]!
        assert_eq!(named(record(0x1000, framed)), 0);
        // `xzr` as the source is not a register to name.
        let mut zero = unit(0x1000, 3, SLOT);
        zero[2].word = 0xaa1f_03e1; // mov x1, xzr
        assert_eq!(named(record(0x1000, zero)), 0);
        // A load from a base other than the thread register.
        let mut other_base = unit(0x1000, 3, SLOT);
        other_base[3].word = 0xf940_0000 | ((0x1f8 / 8) << 10) | (27 << 5) | 30;
        assert_eq!(named(record(0x1000, other_base)), 0);
    }

    #[test]
    fn splitting_a_selected_table_still_names_every_piece_and_nothing_else() {
        use super::super::split_inflated_records;
        let (pieces, stats) = split_inflated_records(vec![fixture_table()]);
        assert!(
            stats.functions_recovered > 0,
            "the split should cut the table"
        );
        let naming = shared_stub_names(&pieces, &header(HASH_3_12, RELEASE));
        let whole = shared_stub_names(&vec![fixture_table()], &header(HASH_3_12, RELEASE));
        assert_eq!(names_of(&naming), names_of(&whole));
    }

    /// A model with one unnamed function per `(start, size)` record.
    fn model_with(records: &[(u64, u64)]) -> ProgramModel {
        let functions = (1..)
            .zip(records)
            .map(|(id, &(start, size))| fun(id, None, None, start, size))
            .collect();
        test_model(vec![], vec![], functions, ordinal_pool(vec![]))
    }

    fn starts(model: &ProgramModel, functions: &[Function]) -> Vec<u64> {
        functions
            .iter()
            .map(|f| model.code(f.code_id).unwrap().range.start_va)
            .collect()
    }

    /// A direct `bl` or `b`.
    fn branch(va: u64, mnemonic: &str, target: u64) -> AsmInstruction {
        let call = bl(va as i64 / 4, target as i64 / 4);
        let encoded = if mnemonic == "bl" {
            call
        } else {
            call & !(1 << 31)
        };
        word(va, encoded, mnemonic, &format!("#{target:#x}"))
    }

    fn caller(entry_va: u64, mnemonic: &str, target: u64) -> FunctionDisassembly {
        record(
            entry_va,
            vec![
                branch(entry_va, mnemonic, target),
                word(entry_va + 4, RET, "ret", ""),
            ],
        )
    }

    #[test]
    fn an_interior_call_into_an_unselected_record_scans_that_record() {
        // The serwalker shape: the wrappers are one record, callers enter it at
        // interior addresses, and the record is outside the selection.
        let model = model_with(&[(0x1000, 0x20), (0xd5_0244, 0x280)]);
        let selection = vec![caller(0x1000, "bl", 0xd5_0264)];
        let (callees, _) = code_out_of_selection(&selection, &model, &[], 0);
        assert_eq!(starts(&model, &callees), vec![0xd5_0244]);
        // With that record decoded as analysis-only, the interior entry the
        // caller targets has its name and effect, and the record is not selected.
        let analysis_only = vec![fixture_table()];
        let view = DisasmView::with_analysis_only(&selection, &analysis_only);
        let naming = shared_stub_names(view, &header(HASH_3_12, RELEASE));
        assert_eq!(
            naming.names.get(&0xd5_0264).map(String::as_str),
            Some("writeBarrierWrapperX1")
        );
        let effect = naming.effects.get(&0xd5_0264).unwrap();
        assert!(!effect.writes_result && effect.preserves_registers);
        assert_eq!(naming.scanned, 1);
        assert_eq!(naming.analysis_only_scanned, 1);
    }

    #[test]
    fn the_code_out_of_the_selection_includes_what_the_model_left_out() {
        const CBZ_3_WORDS_ON: u32 = 0x3400_0060;
        let b = |from, to| bl(from, to) & !(1 << 31);
        #[rustfmt::skip]
        let code = [
            bl(0, 2), RET, // 0x1000, selected
            bl(2, 7), RET, // 0x1008, listed
            NOP,           // 0x1010
            RET,           // 0x1014, listed and never called
            NOP,           // 0x1018, listed without a size
            // 0x101c
            CBZ_3_WORDS_ON, bl(8, 4), RET, bl(10, 6), b(11, 13), RET, bl(13, 15), b(14, 16),
            NOP,           // 0x103c
            // 0x1040, listed: calls the middle of two records and an address with no code
            bl(16, 1), bl(17, 3), bl(18, 1000), CBZ_3_WORDS_ON, RET,
            NOP, RET,      // 0x1054, which no call reaches
        ];
        let model = model_with(&[
            (0x1000, 8),
            (0x1008, 8),
            (0x1014, 4),
            (0x1018, 0),
            (0x1040, 0x14),
        ]);
        let selection = [caller(0x1000, "bl", 0x1008)];
        let (functions, codes) = code_out_of_selection(&selection, &model, &stream(&code), 0x1000);
        let model = ProgramModel {
            functions,
            codes,
            ..model
        };
        let bodies: Vec<_> = model
            .functions
            .iter()
            .map(|f| model.code(f.code_id).unwrap())
            .map(|code| (code.range.start_va, code.range.size, code.provenance))
            .collect();
        assert_eq!(
            bodies,
            [
                (0x1008, 8, Provenance::Exact),
                (0x1010, 4, Provenance::Heuristic),
                (0x1014, 4, Provenance::Exact),
                (0x1018, 4, Provenance::Heuristic),
                (0x101c, 0x20, Provenance::Heuristic),
                (0x103c, 4, Provenance::Heuristic),
                (0x1040, 0x14, Provenance::Exact),
            ]
        );
    }

    #[test]
    fn the_analysis_only_slice_is_never_a_source_of_noreturn_evidence() {
        // A callee that ends in `brk` is judged from its own body even when only
        // the analysis-only slice holds it; call sites inside that slice are not
        // candidates.
        let callee = record(0x2000, vec![word(0x2000, 0, "brk", "#0x1")]);
        let selected = record(
            0x1000,
            vec![
                word(0x1000, 0, "bl", "#0x2000"),
                word(0x1004, 0, "brk", "#0x1"),
            ],
        );
        let slice = vec![callee.clone()];
        let sel = vec![selected];
        assert_eq!(
            non_returning_from_code(DisasmView::with_analysis_only(&sel, &slice)),
            HashSet::from([0x2000])
        );
        assert!(non_returning_from_code(&sel).is_empty());
        // The same call site placed in the slice contributes nothing.
        let hidden = vec![record(
            0x3000,
            vec![
                word(0x3000, 0, "bl", "#0x2000"),
                word(0x3004, 0, "brk", "#0x1"),
            ],
        )];
        let empty: Vec<FunctionDisassembly> = Vec::new();
        assert!(
            non_returning_from_code(DisasmView::with_analysis_only(&empty, &hidden)).is_empty()
        );
    }

    #[test]
    fn a_model_name_is_kept_and_core_names_only_fill_unnamed_bodies() {
        let naming = shared_stub_names(
            &vec![
                fixture_table(),
                record(
                    0x9000,
                    vec![
                        word(0x9000, 0, "mov", "x1, #0x1c4c"),
                        word(0x9004, 0, "movk", "x1, #0x7, lsl #16"),
                        word(0x9008, 0, "b", "#0x9100"),
                    ],
                ),
            ],
            &header(HASH_3_12, RELEASE),
        );
        assert!(naming.names.contains_key(&0x9000));
        let mut names = HashMap::new();
        let mut quality = HashMap::new();
        // The model named the allocation stub with a Derived name (External).
        names.insert(0x9000, "allocate_SizedBox".to_string());
        quality.insert(0x9000, SymbolNameQuality::External);
        let model_named: HashSet<u64> = HashSet::from([0x9000]);
        let mut stats = SymbolMergeStats::default();
        let already = merge_stub_names(&naming, &model_named, &mut names, &mut quality, &mut stats);
        assert_eq!(already, 1);
        assert_eq!(names[&0x9000], "allocate_SizedBox");
        // Its effect is still there, applied by address.
        assert!(naming.effects.get(&0x9000).unwrap().writes_result);
        // Unnamed bodies get the core name, wrappers as External.
        assert_eq!(names[&0xd5_0264], "writeBarrierWrapperX1");
        assert_eq!(quality[&0xd5_0264], SymbolNameQuality::External);
        // The same run with the model silent names the stub as before.
        let mut names = HashMap::new();
        let mut quality = HashMap::new();
        let mut stats = SymbolMergeStats::default();
        merge_stub_names(
            &naming,
            &HashSet::new(),
            &mut names,
            &mut quality,
            &mut stats,
        );
        assert_eq!(names[&0x9000], "allocateClassId113");
        assert_eq!(quality[&0x9000], SymbolNameQuality::Exact);
    }

    #[test]
    fn an_ordinary_function_is_not_a_wrapper() {
        // Real Dart prologue shape with a call: never matches.
        let f = record(
            0x5000,
            vec![
                ins(0x5000, "stp", "x29, x30, [sp, #-0x10]!"),
                ins(0x5004, "ldr", "x30, [x26, #0x1f8]"),
                ins(0x5008, "blr", "x30"),
                ins(0x500c, "ret", ""),
            ],
        );
        assert!(shared_stub_names(&vec![f], &header(HASH_3_12, RELEASE))
            .names
            .is_empty());
    }
}
