## Extra: common code flows through the object-pool and the dispatch table

Dart supports and emits three different instruction patterns when it encounters a method call during compilation. Depending on the context surrounding this method call, a decision will be made out of the three. These possible instructions are:

* Static call: the method's code is referenced directly, no jump through the dispatch table or switchable call path is taken. This call specialization is available when the compiler can determine with certainty what is gonna be the receivers real type during compilation time.

* Dispatch table call: the method's identity is resolved at runtime using the receivers class ID and the method's name, but out of a known list of possible methods, given the interface/abstract class for the receiver is known at compile time and runtime.

* Instance call: also called "switchable call", both the interface type and the actual type are unknown at compile time. This will cause the emission of a switchable call stub that will try and determine, also using the receiver's class ID and the method name, the corresponding implementation, at runtime, and cache its result in the object pool.

Say we have the following code snippet:

```dart
Shape shape = new Circle();
shape.draw();
```

Indeed, this is one very common OOP pattern: upcasting. The general solution for this kind of scenario leads to the implementation of a **virtual table** associated with the runtime type (`Circle` in this case), and the emission of an indirect call through said table. But notice how this would be a non-optimal solution. It is guaranteed that when in the `shape.draw();` call-site, `shape` will always be of type `Circle`. So no virtualization is necessary, it is trivial to know the type at compile time. In this case, Dart performs *devirtualization* on the code, emitting a faster, direct, static call, instead of what would've normally been a dispatch table call. On the documentation itself we read:

"If the compiler can not devirtualize a call site, then it chooses a dispatch mechanism based on whether the receiver's static type is `dynamic` or not. Calls on `dynamic` receiver use switchable calls. All other calls go through a _global dispatch table_."

This statement summarizes very well how one of the three call types above are emitted. Let us see now the code patterns resulting from each resolution type, so that we recognize these instruction sequences and know that we are dealing with such an scenario.

### InstanceCallInstr

This is the most generic case of the three, and as such, it is an optimization candidate for the call specializer (there's a whole source file dedicated to call specialization that I'll be bringing up sometimes). When the compile-time type of the receiver is `dynamic`, instruction is emitted. For ARM64, we can see the following:

`flow_graph_compiler_arm64.cc`

```c++
void FlowGraphCompiler::EmitInstanceCallAOT(const ICData& ic_data,
                                            intptr_t deopt_id,
                                            const InstructionSource& source,
                                            LocationSummary* locs,
                                            Code::EntryKind entry_kind,
                                            bool receiver_can_be_smi) {

  // [...]
  const Code& initial_stub = StubCode::SwitchableCallMiss();
  // [...]

  __ LoadImmediate(R4, 0);
  __ LoadFromOffset(R0, SP, (ic_data.SizeWithoutTypeArgs() - 1) * kWordSize);
  
  // [...]

  CLOBBERS_LR(__ LoadDoubleWordFromPoolIndex(LR, R5, stub_index)); // object pool access
  CLOBBERS_LR(__ blr(LR));
}
```

We can see 4 high-level Dart assembler instructions here:

* `LoadImmediate`
* `LoadFromOffset`
* `LoadDoubleWordFromPoolIndex`
* `blr`

Here, the `__` prefix before an assembler call is a macro defined as follows:

```c++
#define __ assembler()->
```

The third instruction, `LoadDoubleWordFromPoolIndex`, is a "higher-level" Dart assembler instruction, in the sense that the outputted assembly code can be more than one instruction. On the other hand, the other three are simple enough, for example, `__ blr`  literally emits a simple `blr` ARM64 instruction, and `__ LoadImmediate` emits a standalone `movz`. The resulting assembly thus looks like this:

```asm
movz R4, #0
ldr R0, [R15, #receiver_offset] ; receiver_offset = (ic_data.SizeWithoutTypeArgs() - 1) * kWordSize
ldp  R30, R5, [R27, #pool_offset]
blr R30
```

In turn, when compiled, this looks like the following binary output:

```
04 00 00 D2
E0 | RRRR RR01 | 01RR RRRR | F9
7E | P001 0111 | 01PP PPPP | A9
C0 03 3F D6
```

Where R and P are placeholders for the actual value of the constants, and should be treated as wildcards by the decompiler. After the receiver and method are resolved by the runtime call to `SwitchableCallMiss`, the object pool stub entry is patched and replaced by the actual method address, in an analogous manner to how GOT patching works in a dynamically linked ELF executable.

### DispatchTableCallInstr

When the compiler can determine the interface or abstract type during compilation time, but it cannot further know the exact runtime type, it resorts to a dispatch-table call instruction emission. Take for example a function such as this:

```dart
void call_draw(Shape shape)
{
	// [...]
	shape.draw();
}
```

This function can have multiple call-sites, each potentially being capable of passing one or more subtypes as the real runtime type. In an scenario like this, it is impossible to devirtualize a call, thus an indirect jump through the dispatch table is needed. The compiler will emit instructions that record an identifier (offset) and use it to determine during runtime the dispatch-table index, using it together with the runtime type's (class ID) identifier as well, as a composite selector. Let us see the instruction patterns:

`flow_graph_compiler_arm64.cc`

```c++
void FlowGraphCompiler::EmitDispatchTableCall(
    int32_t selector_offset,
    const Array& arguments_descriptor) {
  const auto cid_reg = DispatchTableNullErrorABI::kClassIdReg;
  // [...]
  if (!arguments_descriptor.IsNull()) {
    __ LoadObject(ARGS_DESC_REG, arguments_descriptor);
  }
  const intptr_t offset = selector_offset - DispatchTable::kOriginElement;
  CLOBBERS_LR({
    ASSERT(cid_reg != LR);
    __ AddImmediate(LR, cid_reg, offset);
    __ Call(compiler::Address(DISPATCH_TABLE_REG, LR, UXTX,
                              compiler::Address::Scaled));
  });
}
```

Here, the possible instructions vary given a conditional is being used. Let us take a look at `LoadObject` first and see what it can emit:

```c++
void Assembler::LoadWordFromPoolIndex(Register dst,
                                      intptr_t index,
                                      Register pp) {
  ASSERT((pp != PP) || constant_pool_allowed());
  ASSERT(dst != pp);
  Operand op;

  const uint32_t offset = target::ObjectPool::element_offset(index);
  const uint32_t upper20 = offset & 0xfffff000;
  if (Address::CanHoldOffset(offset)) {
    ldr(dst, Address(pp, offset));
  } else if (Operand::CanHold(upper20, kXRegSizeInBits, &op) ==
             Operand::Immediate) {
    const uint32_t lower12 = offset & 0x00000fff;
    ASSERT(Address::CanHoldOffset(lower12));
    add(dst, pp, op);
    ldr(dst, Address(dst, lower12));
  } else {
    const uint16_t offset_low = Utils::Low16Bits(offset);
    const uint16_t offset_high = Utils::High16Bits(offset);
    movz(dst, Immediate(offset_low), 0);
    movk(dst, Immediate(offset_high), 1);
    ldr(dst, Address(pp, dst));
  }
}
```

We can see that depending on the size of the offset, different instructions are emitted, with:

```c++
movz(dst, Immediate(offset_low), 0);
movk(dst, Immediate(offset_high), 1);
ldr(dst, Address(pp, dst));
```

Resulting in the longest machine-code sequence. The other two instructions look like this:

```c++
void Assembler::AddImmediate(Register dest,
                             Register rn,
                             int64_t imm,
                             OperandSize sz) {
  ASSERT(sz == kEightBytes || sz == kFourBytes);
  int width = sz == kEightBytes ? kXRegSizeInBits : kWRegSizeInBits;
  Operand op;
  if (imm == 0) {
    if (dest != rn) {
      mov(dest, rn);
    }
    return;
  }
  if (Operand::CanHold(imm, width, &op) == Operand::Immediate) {
    add(dest, rn, op, sz);
  } else if (Operand::CanHold(-static_cast<uint64_t>(imm), width, &op) ==
             Operand::Immediate) {
    sub(dest, rn, op, sz);
  } else {
    ASSERT(rn != TMP2);
    LoadImmediate(TMP2, imm);
    if ((dest == CSP) || (rn == CSP)) {
      add(dest, rn, Operand(TMP2, UXTX, 0), sz);
    } else {
      add(dest, rn, Operand(TMP2), sz);
    }
  }
}
```

With 5 possible different emissions, also depending on the immediate operand size. Finally the `Call` helper, being the simplest one out of the three:

```c++
  void Call(Address target) {
    CLOBBERS_LR({
      ldr(LR, target);
      blr(LR);
    });
```
### StaticCallInstr

If a compiler pass manages to de-virtualize a method call, it will become a direct call, and essentially the behavior for this call is identical to that of a globally-scoped function call. At the same time, this instruction does not need any indirection at all and unsurprisingly is thus the simplest out of the three. Rescuing the example above, a static call devirtualization candidate can look like this:

```dart
Shape shape = new Circle();
shape.draw();
```

And the code emitted is the following:

```c++
void Assembler::GenerateUnRelocatedPcRelativeCall(intptr_t offset_into_target) {
  // Emit "bl <offset>".
  EmitUnconditionalBranchOp(BL, 0);

  PcRelativeCallPattern pattern(buffer_.contents() + buffer_.Size() -
                                PcRelativeCallPattern::kLengthInBytes);
  pattern.set_distance(offset_into_target);
}
```

A single `bl <offset>` instruction is emitted. So identifying these is trivial: compute the absolute address from the offset, and find out whether it lies within a `Function` using a reverse PC lookup aided by the instruction table. There's another case, where `CanPcRelativeCall` returns false (indicating that it is NOT possible to use pc-relative calls), but it is equally simple. Instead of a relative offset to the instruction, the absolute address itself is used, simplifying the job.