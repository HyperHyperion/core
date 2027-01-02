# CPU design

This document tells you how the CPU interpreter operates and how to add a CPU feature.

## Crates

| Crate | Contents |
| --- | --- |
| `hh-processor` | The `Processor` trait. The machine uses a CPU only through this trait. |
| `hh-cpu` | The interpreter core, the architectures and the CPU features. |
| `hh-storage` | Main storage, storage keys and expanded storage. All CPUs and channels share them. |
| `hh-crypto` | The ciphers, message digests and random numbers. It knows nothing about the CPU. |
| `hh-service` | The service processor. It knows nothing about the CPU. |
| `hh-machine` | The guest machine. It selects the architecture and makes the CPU. |

## Parts of the interpreter

| Part | Function |
| --- | --- |
| `Arch` | The data and PSW formats of S/370, ESA/390 or z/Architecture. It contains no instructions. |
| `Cpu<A>` | The registers, the PSW and the run loop of one CPU. |
| `Feature<A>` | One CPU feature: its instructions, its facility bits, and the features that it needs. |
| `FeatureSet<A>` | The list of features. Each feature is on or off. |
| `InstructionSet<A>` | The table that connects each operation code to a function. |

The compiler makes a separate interpreter for each architecture. Thus the run loop does not test the architecture.

## Execution of an instruction

1. The CPU fetches the instruction. It applies prefixing and protection, or uses a [saved result](#saved-storage-checks).
2. The CPU moves the PSW address to the next instruction. There is a branch for each instruction length. The host processor predicts this branch. Thus it can start with the next instruction before the current instruction is complete.
3. The CPU uses the first two bytes as an index into the instruction table, and calls the function that it finds. For some operation codes, the function uses byte 5 as an index into a second table.
4. The function decodes the operands and executes the instruction.
5. If the function returns a `Trap`, the CPU does a program interruption.

The CPU builds the table before it starts. Thus the number of features does not change the speed of an instruction. If a feature is off, its table elements cause an operation exception.

## How to add a feature

1. Make a module in `crates/hh-cpu/src/features`. For a large feature, such as vector instructions, make a new crate that uses `hh-cpu`.
2. Make a type with no fields, and implement `Feature` for it.
   - If all architectures can use the feature, write `impl<A: Arch> Feature<A>`.
   - If only z/Architecture can use it, write `impl Feature<ZArch>`.
3. In `install`, add each instruction with its operation code, mnemonic and handler.
4. In `facilities`, return the facility bits. Return a bit only if the feature contains all functions of the facility.
5. In `requires`, return the names of the features that this feature needs.
6. Add the feature to the list in `features/mod.rs`. If the feature is in a different crate, use `FeatureSet::add`.

This example is a full feature:

```rust
pub struct ExecuteExtensions;

impl<A: Arch> Feature<A> for ExecuteExtensions {
    fn name(&self) -> &'static str {
        "execute-extensions"
    }

    fn facilities(&self) -> &'static [u16] {
        &[35]
    }

    fn install(&self, set: &mut Installer<A>) {
        set.add(Nibble(0xC6, 0x0), "EXRL", execute_relative_long);
    }
}
```

`FeatureSet::build` returns an error in these conditions:

- Two features have the same name.
- Two features contain the same instruction.
- A feature is on, but a feature that it needs is off.

## Features for z/Architecture facilities

| Feature | Facility bit |
| --- | --- |
| `n3-instructions` (also in ESA/390) | 0 |
| `dat-enhancement-1` | 3 |
| `asn-and-lx-reuse` | 6 |
| `enhanced-dat-1` | 8 |
| `sense-running-status` | 9 |
| `conditional-storage-key` | 10 |
| `configuration-topology` | 11 |
| `ipte-range` | 13 |
| `extended-translation-2` (also in ESA/390) | 16 |
| `message-security-assist` (also in ESA/390) | 17 |
| `long-displacement` | 18 and 19 |
| `hexadecimal-multiply-add` | 20 |
| `extended-immediate` | 21 |
| `extended-translation-3` | 22 |
| `hexadecimal-unnormalized` | 23 |
| `extended-translation-2-enhancement` | 24 |
| `parsing-enhancement` | 26 |
| `move-with-optional-specifications` | 27 |
| `tod-clock-steering` | 28 |
| `extended-translation-3-enhancement` | 30 |
| `extract-cpu-time` | 31 |
| `compare-and-swap-and-store`, `compare-and-swap-and-store-2` | 32 and 33 |
| `general-instructions-extension` | 34 |
| `float-extension` | 37 |
| `program-parameter` | 40 |
| `float-support-enhancement` | 41 |
| `decimal-float` | 42 and 43 |
| `float-operation` | 44 |
| `distinct-operands`, `high-word`, `load-store-on-condition`, `population-count`, `interlocked-access-1` | 45 |
| `compression-enhancement` | 47 |
| `decimal-float-zoned` | 48 |
| `message-security-assist-5` | 57 |
| `miscellaneous-instruction-extensions-1` to `-4` | 49, 58, 61 and 84 |
| `constrained-transactional-execution` | 50 |
| `local-purging` | 51 |
| `load-store-on-condition-2` | 53 |
| `reset-reference-bits-multiple` | 66 |
| `transactional-execution` | 73 |
| `access-indication` | 75 |
| `message-security-assist-3` and `-4` | 76 and 77 |
| `decimal-float-packed` | 80 |
| `vector` | 129 |
| `vector-enhancements-1`, `-2` and `-3` | 135, 148 and 198 |
| `vector-packed-decimal` | 134 |
| `insert-reference-bits-multiple` | 145 |
| `vector-packed-decimal-enhancements-1`, `-2` and `-3` | 152, 192 and 199 |
| `neural-network-assist` | 165 |
| `bear-enhancement` | 193 |

Some features contain no instructions: `thin-interruption`, the two extended-translation enhancements, `compare-and-swap-and-store-2`, `compression-enhancement`, `conditional-storage-key`, `ipte-range`, `local-purging`, `access-indication`, `sense-running-status` and `vector-packed-decimal-enhancements-1`. They only report their facility bits. The instructions of the related feature examine the bit with `InstructionSet::has_facility`, or the name with `InstructionSet::has_feature`, and use the new functions only if the bit is on.

The `mvs-assist`, `mvs-assist-370`, `signal-processor`, `subchannel-control`, `cancel-subchannel`, `channel-subsystem-call`, `queued-direct-io`, `queue-buffer-state`, `thin-interruption`, `vector-summary`, `channels`, `channel-set-switching`, `store-system-information`, `decimal`, `compression`, `perform-locked-operation`, `page-lock`, `expanded-storage`, `interpretive-execution` and `dat-enhancement-2` features have no facility bit.

The features `hexadecimal-float`, `square-root`, `float-support`, `hexadecimal-float-extensions`, `hexadecimal-float-integers`, `binary-float`, `binary-float-integers`, `decimal-float-integers` and `float-format-conversion` also have no facility bit.

The features `message-security-assist-1` and `-2` have no facility bit. The guest finds them with the query functions.

The `diagnose` feature contains `DIAGNOSE`. It has two functions at this time:

- Function 8 gives an operator command to `Observer::command`. The machine tells if the guest is permitted to use commands.
- Function 308 starts a program again. An operating system uses it to restart the machine, and a boot loader uses it to start the kernel. The CPU ends with `Exit::Restart`, and the machine does the reset and the program load. The function can also read and change the device for the program load.

In Hyperion, function 308 starts no program. It only returns data about the device.

Facility bit 41 is for `float-sign-handling`, `float-register-transfer` and `float-support-enhancement`. The last of these features needs the other two and `decimal-float`, and reports the bit. Thus the guest sees the bit only if all of them are on.

Five features have facility bit 45. `interlocked-access-1` needs the other four, and reports the bit. Thus the guest sees the bit only if all five are on.

## How to write a handler

A handler is a function with two parameters: the CPU and the decoded operands. The type of the second parameter selects the instruction format.

```rust
fn load_address<A: Arch>(cpu: &mut Cpu<A>, op: Rx) -> Result<(), Trap>
```

Many instructions differ only in the operation, the register size and the operand type. Do not write a handler for these. Use a handler maker from `operation.rs`:

| Instruction | Handler |
| --- | --- |
| `AR` | `calculate::<A, Rr, u32, u32>(add)` |
| `AH` | `calculate::<A, Rx, u32, i16>(add)` |
| `AGF` | `calculate::<A, Rxy, u64, i32>(add)` |

Use `HighWord` as the register type for an instruction that operates on the high half of a register. For example, `AHHHR` is `calculate::<A, RrfA, HighWord, HighWord>(add)`.

Handlers for other groups of instructions are in `features/handlers`:

| File | Handlers |
| --- | --- |
| `mod.rs` | Loads, stores, compare-and-swap, and interlocked changes to storage. |
| `bits.rs` | Shifts, rotations, and operations on selected bits. |
| `conditional.rs` | Instructions that compare and then branch or trap, and loads and stores on a condition. |
| `double.rs` | Multiplication and division with a pair of registers. |
| `float.rs` | Loads and stores of floating-point numbers. |
| `long.rs` | Moves and comparisons of long operands with condition code 3. |
| `real_address.rs` | Instructions that load a real address, or that change a table entry and then purge. |
| `reversed.rs` | Loads and stores with the low byte first. |
| `storage_key.rs` | Changes to the storage keys of one or more blocks. |
| `translation.rs` | Instructions that change or find characters with a table, and the Unicode conversions. |

Obey these rules:

- Examine all exceptions before you change registers or storage. The exceptions that complete an instruction, such as fixed-point overflow, are different.
- Do not change the PSW address, except to branch.
- Do not store data in a closure. The table contains only functions, and the compiler rejects a handler that contains data.

## Decimal numbers

The type `packed::Packed` is a packed decimal number of 31 digits or less, with its sign. It keeps all digits in one integer of 128 bits. The operators `+`, `-`, `*`, `/` and `%` calculate the digits and the sign of the result.

- Addition and subtraction process all digits together, and then correct the digits that have a carry.
- Multiplication and division change the digits into binary numbers, and change the result into digits again. Each change joins or divides groups of digits, with one step for groups of 2, 4, 8 and 16 digits.

`examples/speed.rs` measures the decimal instructions. In a test with numbers of different lengths, this multiplication was 10 to 19 times faster than a multiplication of each pair of digits.

Use `Cpu::read_integer` to read a number from storage.

## Floating-point numbers

The module `float` contains the floating-point registers and the arithmetic. The types `u32`, `u64` and `u128` hold the bits of a short, a long and an extended number. The trait `FloatSize` reads these numbers from registers and storage. It also examines that the program is permitted to use the register:

- In S/370, a program has registers 0, 2, 4 and 6. A different register causes a specification exception.
- In ESA/390 and z/Architecture, a bit in control register 0 permits all 16 registers. If the bit is off, a different register causes a data exception with the code 1.
- An extended number is in two registers. The number of the second register is two more.

### Hexadecimal numbers

The type `float::hexadecimal::Number` contains the sign, the characteristic and the fraction of a number. One generic implementation calculates with all three sizes. The fraction is in an integer that has free digits at the left. Thus addition needs no larger integer for the carry and the guard digit.

The arithmetic does not examine the characteristic. The function `complete` writes the result of each instruction, and causes the exceptions for overflow, underflow and significance.

The module `float::wide` multiplies, divides and calculates square roots with 256 bits, for extended numbers.

### Binary numbers

The type `float::binary::Number` contains a binary (IEEE) number of any size. Thus one implementation calculates with all three sizes. An instruction does these steps:

1. `BinaryFloat::unpack` changes each operand into a `Number`.
2. A `Calculation`, for example `Sum` or `Quotient`, makes the exact result. If the result has more than 128 bits, the last bit shows that there are more digits.
3. `Number::round` makes the result short. It sets the flags for the IEEE exceptions, and causes the program interruptions that the masks permit.
4. `BinaryFloat::pack` makes the bits of the result.

The CPU uses the arithmetic of the host for short and long numbers, if the result is the same. These conditions must be true:

- The rounding method is "to the nearest number".
- The flag for an inexact result is on, and its mask is off. Then an inexact result changes nothing in the floating-point-control register. After the first inexact result, the flag stays on until the program sets it to zero.
- The result is a normal number that is not near the limits of its size.

### Decimal numbers with an exponent

The type `float::decimal::Number` contains a decimal floating-point number of any size. The steps of an instruction are the same as for a binary number, with the trait `DecimalFloat`. These things are different:

- The bits of a number contain groups of three digits. Each group has ten bits. Two tables change a group into its value, and a value into its group. A test with numbers of 7 to 34 digits showed that this is approximately as fast as Hyperion for addition and multiplication, and faster for most other operations.
- The coefficient is a binary integer. Thus the CPU uses the integer instructions of the host, and not one operation for each digit.
- A value can have more than one form, for example 1 and 1.0. Each operation prefers one exponent. The type `Exact` contains the result and the preferred exponent, and `Exact::round` selects the nearest exponent that is possible.

The trait `DigitFormat` has one implementation for packed digits and one for zoned digits. Thus each conversion between a number and storage has one handler.

### Conversions between bases

The feature `float-operation` is the `PFPO` instruction. It converts a hexadecimal, binary or decimal number to a format with a different base. The function code in register 0 selects the two formats, the rounding method and the exceptions.

A hexadecimal number is always equal to a binary number. Thus the module `float::radix` contains only two conversions: from `binary::Number` to `decimal::Number`, and from `decimal::Number` to `binary::Number`. The steps are:

1. Multiply by a power of five, or divide by it. Then move the bits, which is a multiplication by a power of two. The result is an integer with 2 or more digits that the largest format does not need.
2. If the result is not exact, set the last digit to one.
3. Use the `round` function of the result type. It rounds correctly, because it knows if there are more digits.

Step 1 is always exact. If the exponent of ten is between -55 and 55, it uses integers of 256 bits. If not, it uses the type `Long`, which has a maximum of 16384 bits.

| Conversion | Time |
| --- | --- |
| Long numbers with a small exponent | 90 to 140 ns for the full loop, with two other instructions |
| Extended numbers with an exponent of approximately 4000 | 6 µs |

The file `tests/data/float_operation.txt` contains random operands with random controls. An exact calculation with fractions, which uses no code of this project, made the results. One million of these cases gave no difference.

### Floating-point control

The type `FloatControl` is the floating-point-control register. It contains the masks, the flags, the data-exception code and the rounding methods.

Facility bit 37 selects the functions of the floating-point-extension facility: the rounding method that prepares for a shorter number, and the masks `M3` and `M4` of the instructions that did not have them before.

### Differences from Hyperion

These instructions follow the architecture, and thus the results are different from Hyperion:

| Instruction | Hyperion |
| --- | --- |
| `LDXR` | Uses an incorrect bit to round. |
| `MXDR` | Writes the low part of the product to an incorrect register. |
| `LXER` | Writes an incorrect characteristic to the second register. |
| `MAER`, `MSER` and others | Do not cause an exception if the characteristic of the product is too large. |
| `MYHR` | Does not permit the second register of a pair. |
| `MAYR`, `MYR` and others | Can change the sign if the characteristic is too large or too small, or if the addend loses digits. |
| `MEEBR`, `LEDBR` and others with a short result | Always give infinity after an overflow. The rounding methods toward zero must give the largest number. |
| `MXBR` and others | Cause the data-exception code 08 if an overflow gives infinity and only the inexact mask is on. The correct code is 0C. |
| `AEBR`, `LEDBR` and others | Set the inexact flag to zero if an overflow or an underflow causes a program interruption. |
| `MXBR` | Gives zero, and not the smallest number, for some results that are much too small, with the rounding method that prepares for a shorter number. |
| `LEDBR`, `LDXBR`, `LEXBR` | Accept incorrect values of `M3`. |
| `LEDBR` | Gives an incorrect result if an operand that is not normalized causes an interruption for an underflow. |
| `FIXBR` | Ignores the rounding method that prepares for a shorter number. |
| `CFEBR`, `CGEBR` and others | Always give zero for an operand that is not normalized, and can cause an incorrect data-exception code. |
| `CLGEBR`, `CLFDBR` and others | Give the largest integer for a large negative number. The correct result is zero. |
| `THDER` | Gives zero for an operand that is not normalized. |
| `TBEDR`, `TBDR` | Round incorrectly with most rounding methods, and give incorrect results below the smallest normal number. |
| `ADTR`, `LEDTR` and others | Ignore the rounding method in the mask for `ADTR`, `CDGTR` and others, and ignore the methods 1 to 7 for all instructions. |
| `ADTR`, `LEDTR` and others | Use an incorrect method for the decimal rounding mode 7 and the mask 15. |
| `ADTR`, `LEDTR` and others | Never cause the quantum exception. |
| `MDTR`, `LEDTR` and others | Set the flag for an overflow or an underflow, but not the flag for an inexact result. |
| `MDTR`, `LEDTR` and others | Give an incorrect result if an overflow or an underflow causes a program interruption. |
| `CGDTR`, `FIDTR` and others | Ignore the mask that prevents the exception for an inexact result. |
| `CLGDTR`, `CLFXTR` and others | Cause the invalid exception for each number with a minus sign. This is incorrect if the rounded result is zero. |
| `QADTR`, `QAXTR` | Exchange the two operands. They change the number that must only give the exponent. |
| `RRXTR` | Can give zero, and an underflow, for a small number. |
| `SRDT`, `SRXT` | Give a NaN if all digits go out of the number. |
| `CUXTR` | Gives digits that are not valid if the number has more than 32 digits. |
| `TDCET`, `TDCDT`, `TDCXT` | Report a normal number with many digits as a number below the smallest normal number. |
| `CPDT`, `CZDT` and others | Do not cause the decimal-overflow interruption. |
| `CPDT`, `CZDT` and others | Do not change the sign if only the digits that are in the result are zero. Thus the script `dfp-080-to-packed` does not pass. |
| `PFPO` | Never sets the condition code to 1, and sets it to 2 after some exceptions that are not an overflow or an underflow. |
| `PFPO` | Loses the minus sign of most decimal results, and the sign of the second register of an extended hexadecimal result. |
| `PFPO` | Gives incorrect results for many numbers with a very large or very small exponent, and never ends for some of them. |
| `PFPO` | Always gives the return code zero. After an overflow or an underflow, the return code must be the exponent that the CPU removed. |

## Vector registers

The module `vector` contains the type `Vector`, and the operations on all of its elements. The left half of the vector registers 0 to 15 is also a floating-point register, so the CPU has one array for both.

The trait `Element` is for the integers that can be an element: `u8` to `u128` and `i8` to `i128`. Each operation of `Element` is for one element. The methods `Vector::map`, `zip` and `zip3` apply it to all elements. The compiler then makes one or a small number of vector instructions of the host.

The lists in `features/vector/mod.rs` contain one line for each instruction that does the same operation on all elements:

```rust
0xE7F3 "VA" [u8 u16 u32 u64 u128] |a, b| a.wrapping_add(b);
0xE7FC "VMNL" [u8 u16 u32 u64; 198: u128] |a, b| a.min(b);
```

The line contains the operation code, the mnemonic, the types of the elements and the operation. A type after a facility number needs this facility. A different element size causes a specification exception.

| File | Instructions |
| --- | --- |
| `mod.rs` | The lists of operations on all elements. |
| `integer.rs` | Sums, products and divisions that are not the same for all elements. |
| `permute.rs` | Instructions that move elements. |
| `shift.rs` | Shifts of the full vector, and bit operations. |
| `storage.rs` | Loads and stores. |
| `string.rs` | Searches for characters and strings. |
| `float/arithmetic.rs` | Calculations with floating-point numbers, and changes of their signs. |
| `float/compare.rs` | Comparisons of floating-point numbers, and tests of their classes. |
| `float/convert.rs` | Changes of the size, and conversions between integers and floating-point numbers. |
| `float/select.rs` | The larger and the smaller number, with the rules of each programming language. |
| `decimal/mod.rs` | The controls and the results that all packed-decimal instructions have. |
| `decimal/arithmetic.rs` | Calculations with packed decimal numbers, and shifts of their digits. |
| `decimal/convert.rs` | Conversions between binary integers and packed decimal numbers. |
| `decimal/inspect.rs` | Comparisons and tests of packed and zoned numbers, and changes of their signs. |
| `decimal/zoned.rs` | Conversions between packed and zoned numbers. |
| `decimal/hexadecimal.rs` | Conversions between packed and hexadecimal floating-point numbers. |
| `neural.rs` | The query function of `NNPA`, and conversions of its 16-bit numbers. |

Obey these rules:

- Use `VectorInstaller::add`. It examines the bits in control register 0 that permit vector instructions.
- Do not keep a vector in an `u128` for a calculation with elements. The compiler then does not make vector instructions. Use `Vector::bits` only for an operation on the full vector.
- If the compiler does not find the correct instruction of the host, put a function in `vector/host.rs`. It examines the host when the program runs, and has a version for all hosts. `VGFM` uses such a function.

### Floating-point numbers in vectors

An element has the same result as the instruction for one number, and the code of `float::binary` calculates it. Only the exceptions are different: if an IEEE exception in one element causes a program interruption, the instruction changes no element and no flag. The vector-exception code contains the number of the element.

`set_elements` in `features/vector/float/mod.rs` obeys these rules. It gives a copy of the floating-point-control register to the operation of each element, and writes the results only if all elements are correct.

If the host can calculate the results, `all_on_host` in `arithmetic.rs` processes all elements together, and the compiler makes vector instructions of the host. The conditions are the same as for one number. If one result is possibly not correct, the CPU calculates all elements again with the exact method.

### Packed decimal numbers in vectors

A register contains one number with 31 digits and a sign. The type `Packed` of the `decimal` feature contains it, and does the additions, divisions and comparisons. The type `LongPacked` has 64 digits, and contains results that are too long for a register, for example a product.

The type `Control` contains the number of digits in the result, the mask, and the bit that ignores an overflow. `Control::complete` writes each result. It removes the digits that do not fit, selects the sign, sets the condition code, and causes the interruption.

### Numbers for neural networks

The CPU can convert numbers to and from the 16-bit format that `NNPA` uses. It does not do calculations with tensors, and `NNPA` reports this to the program. Hyperion has the same functions.

Each conversion has two functions. The function with `ordinary` in its name is correct for normal numbers and for zero. It has no branches, so the host converts all elements together. If one element is different, the CPU calculates all elements again with the other function, which also finds the exceptions. This makes the conversion of 8 normal numbers from 16 to 16 bits approximately eight times as fast.

### Differences from Hyperion

These instructions follow the architecture, and thus the results are different from Hyperion:

| Instruction | Hyperion |
| --- | --- |
| `VMH`, `VMLH`, `VMAH` and `VMALH` with quadwords | Lose a carry in the product for some operands. |
| `VAVG` with words | Gives an incorrect sign if the sum does not fit in a word. |
| `VAVG` with quadwords | Gives an incorrect sign if the operands have different signs. |
| `VAVG`, `VAVGL` with quadwords | Operate without facility 198. |
| `VPOPCT` with elements larger than a byte, `VLLEZ` with `M3` = 6 | Operate without facility 135. |
| `VLLEZ` | Sets the register to zero before an access exception. |
| `VLM`, `VSTM` | Can change some registers or storage before an access exception. |
| `VFA`, `VFLR` and others | Set flags before a vector-processing exception. |
| `VFCE`, `VFCH`, `VFCHE` | Change elements of the result before a vector-processing exception. |
| `VFA`, `VFM`, `VFMA`, `VFLR` and others | Always give infinity after an overflow. The rounding methods toward zero must give the largest number. |
| `VFMA` and others | Do not cause the underflow exception if the product is zero and the addend is less than the smallest normal number. |
| `VFMS`, `VFNMA`, `VFNMS` with extended numbers | Do not change the sign of an infinity and of some finite numbers. |
| `VCGD`, `VCLGD` | Use the mask `M3` and not `M5` as the rounding method. |
| `VCGD` | Always gives zero for an operand that is not normalized. |
| `VCLGD` | Gives the largest integer for a large negative number. The correct result is zero. |
| `WFK` | Does not set the flag for an invalid operation. |
| `VFMAX`, `VFMIN` with `M6` = 8 | Do not ignore the signs of two finite numbers. |
| `VFMAX`, `VFMIN` with `M6` = 9 to 12 | Keep the sign of the result. The correct sign is plus. |
| `VFMAX` with `M6` = 3 | Gives the smaller number for a negative number and minus zero. |
| `VAP`, `VSP`, `VCP`, `VDP` and others | Use zero as the operand if the instruction makes its sign positive, and the sign code is not valid. |
| `VPSOP` | Uses the sign in vector register 1, and not the sign of the operand. |
| `VPSOP` | Can find an overflow incorrectly if the number has one digit more or less than the result. |
| `VSRP` | Shifts to the left if the program wants a shift of 49 to 64 digits to the right. |
| `VSRP` | Does not report an overflow for a shift of more than 31 digits to the left. |
| `VPKZR` | Causes the fixed-point-overflow interruption. The correct one is the decimal-overflow interruption. |
| `VCVD`, `VCVDG`, `VCVDQ` | Keep a minus sign if only the digits that do not fit are not zero. |
| `VCVB`, `VCVBG` | Report an overflow for a negative zero. |
| `VCSPH` | Loses digits of large and small numbers. |
| `VTP`, `VTZ` | Do not examine all digits for some lengths, and use incorrect bytes for a separate sign. |
| `VCNF`, `VCRNF` | Do not report the exception for a number that becomes too large when it is rounded, and for the magnitude 2^-31. |
| `VCNF`, `VCFN` and others | Put the vector-exception code into the floating-point-control register without an interruption. |

Five Hyperion scripts contain the incorrect results, and thus do not pass: `zvector-e6-20-NNPconvert`, `zvector-e6-21-VCRNF`, `zvector-e7-01-MinMaxAvg`, `zvector-e7-09-multiply` and `zvector-e7-10-multiplyAdd`.

## Address translation

An operand is a `Location`: an address, and the `Space` that contains it. The `Space` tells how the instruction selects the address space:

| `Space` | Use |
| --- | --- |
| `Space::from(register)` | Usual operands. In the access-register mode, the access register with the same number selects the address space. |
| `Space::INSTRUCTION` | Instructions, and operands with a relative address. |
| `Space::REAL` | Real addresses. The CPU does not translate them. |
| `Space::PRIMARY`, `SECONDARY`, `HOME` | Instructions that use one address space in all modes. |

Use `Cpu::operand` or `Cpu::register_operand` to get a `Location`, and `Cpu::after` to get a location after it. Then give it to `fetch`, `store` or `span`. Thus a handler does not contain code for address translation.

The module `translation` contains the translation:

| File | Contents |
| --- | --- |
| `mod.rs` | `Cpu::map`, which finds the address space, translates an address and saves the result. |
| `s370.rs`, `esa390.rs`, `z.rs` | The translation tables of each architecture. |
| `lookaside.rs` | The translation-lookaside buffer. It contains 1024 blocks for each CPU. |
| `access_buffer.rs` | The saved results of the storage checks. See [Saved storage checks](#saved-storage-checks). |
| `access_list.rs` | Access-register translation. |
| `address_space.rs` | The numbers of address spaces, and the primary and secondary address space in the control registers. |
| `dispatchable_unit.rs` | The control table of a program, for `BSG` and `BSA`. |

Obey these rules:

- To find if two operands overlap, use `Overlap::new` with their spans. It compares absolute addresses. Two different virtual addresses can be the same byte.
- To find if two operands are in the same address space, use `Cpu::is_same_space`.
- An instruction that changes translation tables, and that must have an effect on all CPUs, calls `Cpu::purge_all_cpus` after the change.

### Saved storage checks

Before an access, a CPU translates the address, applies prefixing, examines protection, and records the access in the storage key. The CPU saves the result of these steps for the full block in `AccessBuffer`. The next access to the block needs one comparison. The buffer contains 256 blocks with operands, and one block with instructions.

A result is valid only while the same rules apply:

| Event | Effect |
| --- | --- |
| The PSW has a different access key or address space | Each result contains these bits of the PSW. The CPU can use a result again when the bits are the same again. |
| The CPU purges its lookaside buffer | Deletes all results. |
| The prefix, or control register 0, 1, 7 or 13 changes | Deletes all results. |
| A CPU changes a storage key, or sets a reference bit to zero | `StorageKeys::version` changes. This deletes all results in all CPUs. |
| The host program changes the pages of a virtual machine | The host purges all CPUs. Thus this also deletes the results of the virtual machine. |

Thus obey this rule: after a change of the prefix, or of a control register for address translation or protection, call `Cpu::forget_accesses`.

The CPU does not save these results:

- An operand in the access-register mode, or in an address space that does not agree with the PSW.
- An access to address 0 to 8191, if low-address protection or the fetch-protection override can apply to a part of the block.

The CPU does not compare the version of the storage keys when it fetches an instruction. It deletes the block with instructions after each interval of 1024 instructions or less. Thus a new storage key can have an effect on instructions after this delay.

### Calls and moves between address spaces

The module `features/cross_memory` contains the instructions that use more than one address space:

| Feature | Instructions |
| --- | --- |
| `dual-address-space` | `PC`, `PT`, `SSAR`, `EPAR`, `ESAR`, `LASP`, `MVCK`, `MVCP`, `MVCS` |
| `asn-and-lx-reuse` | `PTI`, `SSAIR`, `EPAIR`, `ESAIR` |
| `linkage-stack` | `BAKR`, `PR`, `EREG`, `EREGG`, `ESTA`, `MSTA` |
| `subspace-group` | `BSG` |
| `branch-and-set-authority` | `BSA` |
| `move-with-source-or-destination-key` | `MVCSK`, `MVCDK` |
| `move-page` | `MVPG` |
| `move-with-optional-specifications` | `MVCOS` |
| `trap` | `TRAP2`, `TRAP4` |
| `resume-program` | `RP` |

S/370 has only the first of these features.

The module `linkage_stack` reads and writes the linkage stack. The trait `StackFormat` contains the differences between the formats of ESA/390 and z/Architecture. S/370 does not implement this trait, because it has no linkage stack.

Obey these rules:

- To access an operand with a different key or address mode, use `Cpu::with_psw`. It changes the PSW only for the access.
- An instruction that changes more than one register or storage area must find each exception before its first change. For example, `PR` first examines all address spaces and then loads the registers.

### The trace table

The module `tracing` writes entries in the trace table. `Arch::TRACING` contains the bits of control register 12 that select the functions. S/370 has no trace table, and its bits are zero. ESA/390 has no trace of the address mode.

| Function | Events |
| --- | --- |
| Branch | `BALR`, `BASR`, `BASSM`, `BAKR`, `BSA`, `BSG`, `RP`, `TRAP2`, `TRAP4` |
| Address mode | `BASSM`, `BSM`, `SAM24`, `SAM31`, `SAM64`, `PC`, `PR`, `RP`, if the 64-bit mode starts or stops |
| Address space | `BSG`, `PC`, `PR`, `PT`, `PTI`, `SSAR`, `SSAIR` |
| Explicit | `TRACE` (feature `tracing`), `TRACG` (feature `tracing-long`) |

`TraceEntry` makes the contents of an entry. Obey these rules in a handler:

- Calculate the PSW after the instruction, and give it to the trace function. Then use `Cpu::branch_to` with the same PSW.
- Call the trace function after all other checks, and before the first change. A full table causes an exception, and the exception nullifies the instruction.
- If a step after the trace function can also cause an exception, use the `prepare` function first. Write the entry with `Cpu::commit_trace` after the last check.

Entries are different from Hyperion in these cases. The z/Architecture manual gives the correct result:

- For a branch in the 64-bit mode to an address from 80000000 to FFFFFFFF, Hyperion writes an entry with a 31-bit address. This CPU writes an entry with a 64-bit address.
- For `BSA` in the 64-bit mode, Hyperion writes an entry with a 24-bit address.
- Hyperion can write an entry for an instruction that then causes an exception. It does not move the address in control register 12, thus the next entry replaces this one.

### Purges in all CPUs

`CpuGroup` in `hh-storage` sends purge requests. The CPU that sends a request waits until each CPU that executes instructions completes its instruction and deletes its saved results. It does not wait for a CPU that is stopped. The run loop examines one number between two instructions to find a request.

A CPU can also pause the group. The other CPUs then wait between two instructions until the CPU ends the pause. Transactional execution uses this function.

## Long operands

Some instructions have operands of many megabytes, for example `MVCL`. Their handlers use `LongOperand`, which reads an address and a length from a pair of registers.

1. The handler operates on one part of the operand, 256 bytes or less.
2. It calls `LongOperand::advance`, which writes the new address and length to the registers.
3. After 4096 bytes, the handler stops. It sets condition code 3, or calls `Cpu::repeat_instruction`. The Principles of Operation tell you which one is correct for each instruction.

Thus the registers are always correct when an exception occurs, and an interruption does not wait for a long operand.

The string instructions (`MVST`, `CLST` and `SRST`) stop at the end of a page, as in Hyperion, because Hyperion's tests examine the number of bytes.

## Unicode conversions

`unicode.rs` contains the encodings. Each encoding is a type that implements the `Encoding` trait: `Utf8`, `Utf16` and `Utf32`. One handler, `convert_characters`, executes all six instructions. For example, `CU12` is `convert_characters::<A, Utf8, Utf16>`.

The function `convert` examines 16 code units together. If each of them is a full character in the two encodings, the host converts them with vector instructions. If not, the function converts these characters one at a time. Plain text uses the fast procedure.

## Host vector instructions

Instructions with storage operands use the vector instructions of the host where possible. Obey these rules when you write such an instruction:

- Examine access with `Cpu::span`. Then read and write the full operand with `Cpu::read_span` and `Cpu::write_span`, or with `fetch_bytes` and `store_bytes`. Do not access one byte at a time.
- To copy or compare an operand that is in one block, use `MainStorage::copy` and `MainStorage::compare`. They do not need a buffer.
- Do the calculation on buffers in local variables, in a loop without branches. The compiler then makes vector instructions.
- To find a byte, use the functions in `search.rs`. A loop that stops at the first match does not become vector instructions.
- If the operands can overlap, make sure that the result is the same as for one byte at a time.

`hh-storage` contains the vector copy and the vector comparison. On x86-64 hosts they use SSE2, AVX and AVX2 if the host has them, and `REP MOVSB` for long blocks. On other hosts they use atomic integers of 64 bits. Other CPUs can change storage at the same time, so a plain vector access is not permitted in Rust. See `block.rs`.

## Instructions that access the same blocks many times

`CMPSC` reads thousands of dictionary entries. It is slow to examine storage protection for each of them. Such a handler uses `Blocks`, which remembers the absolute address of each block. It examines access to a block one time only.

Make a new `Blocks` value for each instruction. A different instruction can change the storage keys or the PSW key.

`CMPSC` also collects its result in a buffer, and writes 256 bytes or more at a time. If an exception occurs, it writes the complete symbols first. Then it updates the registers.

## Locked operations

`PLO` holds a lock while it reads and changes its operands. The locks are in `ProgramLocks` in `hh-storage`, because all CPUs share main storage. The program lock token in register 1 selects one of 32 locks. Two CPUs that use different tokens thus usually do not wait for each other.

The compare-and-swap instructions do not use these locks. They use the atomic instructions of the host.

## Transactional execution

The code is in `crates/hh-cpu/src/transaction`:

| File | Contents |
| --- | --- |
| `mod.rs` | The start, the end and the abort of a transaction, and the diagnostic block. |
| `footprint.rs` | The private copies of the storage that the transaction uses. |
| `restriction.rs` | The instructions that a transaction must not execute. |

`Cpu::reach` translates the addresses of all operands. In a transaction, it gives the address of a private copy. Thus the instructions do not contain code for transactions, and the run loop has no more work when there is no transaction.

1. At the first access to a line of 256 bytes, the CPU keeps the initial contents of the line and makes a private copy.
2. Instructions load from the private copies and store into them. The other CPUs do not see the changes.
3. At the outermost `TEND`, the CPU pauses the other CPUs. It compares main storage with the initial contents of all lines. If they are equal, it writes the changed lines. If not, the transaction aborts because of a conflict.
4. If the transaction changed no lines, the CPU does not pause the other CPUs.

A transaction can use a maximum of 256 pages. `PrivateArea` in `hh-storage` contains the copies.

A program does not have an abort handler for a constrained transaction. Thus the CPU must complete it at some time. After four aborts, the CPU pauses the other CPUs during the full transaction.

Before a program exception in a transaction, the CPU examines if there is a conflict. Data from different times can cause an exception that is not correct. In this condition, the transaction aborts because of the conflict.

### Differences from Hyperion

| Condition | Hyperion | HyperHyperion |
| --- | --- | --- |
| A restricted instruction, or too many levels, in a transaction that is not constrained | Causes a program interruption. | Aborts with code 11 or 13 and condition code 3. There is no interruption. |
| An operand of more than four octowords in a constrained transaction | Aborts. | Does not examine this limit. The architecture also does not permit such a program. |
| Abort because of a random number | Uses different abort codes. | Always uses code 255. |

## Program-event recording

Program-event recording is for debuggers. A control program selects events in the control registers 9 to 11. When an event occurs, the CPU causes a program interruption after the instruction. The code is in `program_event.rs`.

| Event | S/370 | ESA/390 | z/Architecture |
| --- | --- | --- | --- |
| The instruction branches | Yes | Yes | Yes |
| The instruction is in the area | Yes | Yes | Yes, after or before the instruction |
| The instruction stores data in the area | Yes | Yes | Yes |
| The instruction changes a general register | Yes | | |
| The instruction stores data at a real address | | Yes | Yes |
| The instruction sets a storage key in the area | | | Yes |
| The instruction uses a register that contains zero to address storage | | | Yes |
| The instruction ends a transaction | | | Yes |

If the control program selects an event, or if there is a transaction, the run loop uses `Cpu::step_with_checks`. Otherwise, it uses the fast function, which does not examine events. `Cpu::checks_accesses` tells if the CPU must examine each storage access. This is the only test that an access does when there are no events and no transaction.

A handler does not contain code for events, with these exceptions:

- A function that branches and does not use `Cpu::branch` or `Cpu::branch_to` calls `Cpu::note_branch`.
- An instruction that sets a storage key uses `update_key`.
- An instruction that stores data at a real address for a program calls `EventRecorder::record`.

### Differences from Hyperion

| Condition | Hyperion | HyperHyperion |
| --- | --- | --- |
| An instruction uses a register that contains zero to address storage | Causes the interruption and does not execute the instruction. The old PSW points to the next instruction. | Executes the instruction, and then causes the interruption. |
| A register contains zero, but the instruction does not access storage with it | Can cause an event. | Does not cause an event. |
| An S/370 instruction changes a general register | Causes an event only for some instructions. | Compares the registers before and after each instruction. There is no event if the value stays the same. |

The Hyperion script `PERZAD` needs the first of these differences. Thus it does not pass.

These instructions have a register with a real address, and do not cause the event for an address of zero: `LURA`, `STURA`, `IPTE`, `IDTE` and `CRDTE`.

## Clock, timers and external interruptions

All CPUs of a machine share one time-of-day clock, `Clock` in `hh-processor`. Each CPU has its own clock comparator and CPU timer. An S/370 CPU also has the interval timer.

The run loop does not examine the timers for each instruction, because it is slow to read the host clock. It examines them at these times:

- After 1024 instructions.
- After an instruction that sets `Cpu::attention`. An instruction must set it if it can stop the CPU or permit an interruption. Examples are a change of the PSW, of a control register or of a timer.

An instruction that stores a timer calls `Cpu::yield_to_timer` first. Thus a program does not see an expired timer before the interruption occurs.

When the CPU is in a wait state that an interruption can end, `Processor::run` returns. `Processor::wait_time` then gives the time until the next timer interruption, so that the host thread can sleep.

### Steering of the clock

The feature `tod-clock-steering` contains `PTFF`. The time-of-day clock is the sum of three parts:

- The physical clock. It shows the time of the host, and a program cannot change it.
- The TOD offset, which is the result of the steering. Each change of a steering rate starts an episode, and the offset changes with the time in the episode.
- The TOD epoch difference. `SCK` and the function `STO` change it.

If the steering rate is zero, `Clock::now` adds only one number to the host time. Otherwise, it uses a lock and calculates the offset.

The results are different from Hyperion in these cases. The z/Architecture manual gives the correct result:

- A new episode starts immediately. In Hyperion, it starts at the next use of the clock.
- The function `STO` replaces the TOD epoch difference. In Hyperion, it starts an episode and replaces the TOD offset.
- A function code that does not exist causes a specification exception. In Hyperion, the condition code is 3 if the code is for a control function.

The function `STOU` has no effect. `LPP` only examines its operand, because this CPU does not measure programs.

## Signals between CPUs

The feature `signal-processor` contains `SIGP`. A CPU does not change the state of a different CPU. It puts the signal into the mailbox of that CPU, and the CPU that owns the mailbox does the work between two instructions. Thus the registers of a CPU need no lock.

`SignalGroup` in `hh-processor` connects the CPUs of a machine. Each CPU has a `Port`, with functions to send and to receive signals:

| Signal | Work |
| --- | --- |
| Orders, such as start, stop, restart, reset and store status | The run loop does the order. Until then, most signals to this CPU get condition code 2. |
| External call and emergency signal | The CPU does an external interruption. Its priority is higher than that of the timers. |
| Sense | The sender reads the state from the mailbox. |

The run loop examines its mailbox when it examines the timers. This test reads one atomic number, and uses no lock.

A CPU is in the stopped state after a reset. `Processor::run` then returns `Exit::Stopped`, until `Processor::start`, `Processor::restart` or a signal starts the CPU.

`Machine::run` in `hh-machine` uses one host thread for each CPU. A CPU that cannot continue waits for a signal, and uses no host time. The run ends when all CPUs wait and no signal is pending, or at the time limit.

The results are different from Hyperion in these cases:

- In Hyperion, a CPU stops when it loads a PSW for a wait state that permits no interruptions. Here, the CPU stays in the operating state, as the Principles of Operation tells.
- Hyperion gives condition code 2 if two CPUs execute `SIGP` at the same time. Here, this is not necessary.
- An initial CPU reset cannot add a CPU to the machine.

### Functions of the operator

`Machine::serve` runs the CPUs as `Machine::run` does, but it has no time limit, and it continues when no CPU can continue. The operator, a terminal or a timer can thus start a CPU again. A different host thread ends the function with `Interrupter::interrupt`, and can then use the full machine.

These functions do not need the full machine. They are possible while the CPUs run:

| Function | How to do it |
| --- | --- |
| Start, stop or restart of a CPU | `SignalGroup::order` |
| Interrupt key | `System::press_interrupt_key` |

`Machine::load` does an initial program load:

1. It does a system reset, or a clear reset. A z/Architecture machine changes to ESA/390.
2. It stores a command at address 0. The command reads 24 bytes to address 0, and the channel continues with the command at address 8.
3. It waits for the end of the channel program. An error gives the status of the device, the status of the channel and the sense data.
4. It stores the identification of the device at address X'B8'. In S/370 BC mode, the PSW gets the device address.
5. It loads the PSW from address 0 and starts the CPU.

`Observer::halted` tells the operator that a CPU cannot continue.

### Change of the architecture

A program can change the architecture of the machine between ESA/390 and z/Architecture with an order of `SIGP`. In ESA/390, the feature `z-architecture-mode` (facility bit 1) permits this. All other CPUs must be stopped.

The interpreter selects the architecture when the compiler makes the program. Thus a CPU cannot change its own architecture. `Processor::run` returns `Exit::ChangeMode`, and `Machine::run` then does these steps:

1. It makes new CPUs for the new architecture.
2. It gets the state of each old CPU as a `CpuState`, which does not depend on the architecture.
3. It changes the state as the order tells, and gives it to the new CPU.
4. It continues the run.

If a PSW is not valid in the new architecture, the CPU does a program interruption. ESA/390 does not have control registers with 64 bits. Thus a CPU keeps the high halves and the PSW in `CapturedState`, and a second order can restore them.

## Input and output

`System` contains the `ChannelSubsystem` of the machine. See [Channel design](CHANNELS.md). The CPU has these groups of instructions for it:

| Feature | Architecture | Instructions |
| --- | --- | --- |
| `subchannel-control` | ESA/390 and z/Architecture | `SSCH`, `TSCH`, `MSCH`, `STSCH`, `HSCH`, `CSCH`, `RSCH`, `TPI`, `SAL`, `STCPS`, `STCRW`, `RCHP` and `SCHM` |
| `cancel-subchannel` | ESA/390 and z/Architecture | `XSCH` |
| `channel-subsystem-call` | ESA/390 and z/Architecture | `CHSC` |
| `queued-direct-io` | ESA/390 and z/Architecture | `SIGA` |
| `queue-buffer-state` | z/Architecture | `EQBS` and `SQBS` |
| `thin-interruption` | z/Architecture | None. `CHSC` has the request 0021 only if the feature is on. |
| `vector-summary` | z/Architecture | `SVS` |
| `channels` | S/370 | `SIO`, `SIOF`, `RIO`, `TIO`, `CLRIO`, `HIO`, `HDV`, `TCH` and `STIDC` |
| `channel-set-switching` | S/370 | `CONCS` and `DISCS` |

An instruction only examines its operands and calls a function of `Subchannel`. The function does not wait for the device.

`CHSC` has these requests: 0002 (channel paths), 0004 (subchannels), 0006 (control units), 0010 (functions of the channel subsystem), 0012 (partition), 0021 (indicators for data queues) and 0024 (data queues). A program finds the functions of the other features with the request 0010.

The CPU examines the queue of input/output interruptions at the same time as its timers. If no interruption is pending, this is one load from host storage. `Arch::input_output_mask` returns the classes that the PSW and the control registers permit. In S/370, a class is a channel. External interruptions are first.

If the channel subsystem has a report about a device, the CPU does a machine-check interruption. This interruption is before all others. The CPU writes its registers to the save area. In z/Architecture, it also writes the vector registers if the program prepared an area for them.

The channel subsystem wakes the CPUs that wait when there is a new interruption. `Machine::run` continues while a channel program runs, although all CPUs wait.

## Information about the machine

`System` in `hh-processor` contains the data that all CPUs of a machine share: the signals, the topology and the `Identity`. The identity contains the names and numbers that the guest can read with `STIDP` and `STSI`. The default values are those of Hyperion, because some guest programs examine them. `Machine::set_identity` changes them.

`STSI` describes the machine, the logical partition, and the topology. Hyperion calculates the speed of the CPU from the instructions that it executed. Here, the speed is a constant, so that the guest gets the same numbers each time.

`PTF` records the polarization, and `STSI` reports it. It has no other effect, because all CPUs get the same host time.

## Service processor

`SERVC` requests a function of the service processor. The `service-call` feature examines the operands, and makes a `MachineFacts` value that describes the machine. `ServiceProcessor::call` does the function. It reads a copy of the control block, and writes the copy back when the function is complete.

| Function | Code |
| --- | --- |
| Describe the machine | `00020001` |
| Describe the channel paths | `00030001` |
| Describe the channel subsystem | `001C0001` |
| Describe the expanded storage | `00250001` |
| Send an event to the operator | `00760005` |
| Read an event from the operator | `00770005` |
| Exchange the types of events that each side accepts | `00780005` |

Each other function has the response "invalid command".

If the program does not request an immediate function, an external interruption with the code `2401` tells it that the function is complete. The same interruption tells it that there is a new event. It has the lowest priority of the external interruptions.

`ServiceProcessor` gives the messages of the operating system to an `Operator`. `hh-system` implements this trait and makes an event from each message.

Linux does not tell the code page of its messages. They contain the character X'4A' (a left bracket) from the first line. This character shows that code page 500 applies.

`Machine::load_images` does an initial program load from data in host storage. `ProgramFiles` in `hh-system` reads the files, and writes the command line and the place of the initial RAM disk into a Linux kernel.

### Differences from Hyperion

- The service processor cannot configure a CPU or a vector facility, and it has no 3270 console.
- Hyperion loads only `.ins` files and core images. It cannot change the command line of a Linux kernel.

## Message-security assist

The instructions `KM`, `KMC`, `KMF`, `KMO`, `KMCTR`, `KMAC`, `KIMD`, `KLMD`, `PCC`, `PCKMO` and `PRNO` do cryptographic operations. Register 0 contains a function code, which selects the algorithm.

The crate `hh-crypto` contains the algorithms. The feature in `features/message_security` connects them to the registers and main storage:

| Module | Contents |
| --- | --- |
| `messages.rs` | The instructions that process a message. The function `process` contains the sequence that they have in common. Each operation is a type that implements the `Transform` trait. |
| `keys.rs` | The keys in the parameter block, and `PCKMO`. |
| `computation.rs` | `PCC`. |
| `random.rs` | `PRNO`. |

### Functions of an extension

An extension adds functions to instructions of a different feature. In `install`, it calls `Installer::add_functions` with the operation code and the function codes. The instruction set keeps one bit for each function code. The query function stores these bits, and a function that has no bit causes a specification exception. Thus the instructions do not test which extensions are on.

To add a function, add its code to `FUNCTIONS` in `message_security/mod.rs`. Then add the algorithm.

### Protected keys

`PCKMO` enciphers a key with a wrapping key that the guest cannot read. `System` contains the wrapping keys, because all CPUs use the same keys. Each clear reset makes new wrapping keys. An instruction that gets a protected key from before the reset sets condition code 1.

### Host instructions

AES, SHA-1, SHA-256 and the Galois authentication code use the cryptographic instructions of the host, if it has them. The modes `Independent`, `Tweaked` and `Chained` (only to decipher) process a maximum of 16 blocks at the same time. `KMCTR` does this also. In the other modes, each block needs the result of the block before it.

Hosts have no instructions for DEA. The module `dea.rs` uses tables, and processes four independent blocks at the same time. With synthetic data, TDEA is two times faster than with the crate `des` for dependent blocks, and six times faster for independent blocks.

Use this command to measure the algorithms:

```sh
cargo run --release -p hh-crypto --example speed
```

### Differences from Hyperion

| Instruction | Hyperion | HyperHyperion |
| --- | --- | --- |
| `PRNO`, function 3 | Gives random numbers of the host. Only one known answer is correct. | Calculates the numbers that the architecture specifies. The same seed always gives the same numbers. |
| `PRNO`, function 3 with no seed | Gives random numbers. | Causes a data exception. |
| `PRNO` with a seed of more than 512 bytes | Writes past the end of a buffer. | Causes a specification exception. |
| `KMCTR` with the result in the place of the message | Does not move the address of the counters. | Moves the address. |
| `KM`, `KMC` and others with overlapping operands | Processes one block at a time. | Processes a maximum of 256 bytes at a time. The architecture does not specify the result, unless the operands are at the same address. |

## MVS assists

The `mvs-assist` and `mvs-assist-370` features do frequent work of the MVS control program. The instructions read and change control blocks that the control program made. All architectures have the instructions for the local lock and the CMS lock. Only S/370 has the other instructions.

If an instruction cannot do its work, it branches to a routine of the control program. The control program gives the address of this routine.

- An instruction for a lock makes sure that it can store the locks-held word before it changes the lock. Thus an access exception cannot occur after the lock changes. Hyperion does not always do this.
- The instructions that release a lock examine the suspend queue and change the lock as one interlocked operation, if the address of the lock is a multiple of eight. Hyperion uses separate operations.
- The trace instructions examine their operands but make no trace entry. Hyperion operates the same way.

## Expanded storage

Expanded storage contains blocks of 4096 bytes. ESA/390 and z/Architecture programs can only copy these blocks to and from main storage. `ExpandedStorage` in `hh-storage` contains the blocks, and `System` contains the `ExpandedStorage` of a machine. `Machine::set_expanded_storage_size` changes its size. A new machine has none.

- `PGIN` and `PGOUT` copy a block. The program gives a real address and the number of the block.
- `MVPG` copies a page of an address space. If the page-table entry is invalid, the `ExpandedPage` type examines if the page is in expanded storage. Only one of the two pages can be there.
- `IESBE` changes a page-table entry. Then the page is not in expanded storage.

The `PageEntry` trait in the `translation` module knows the place and the size of a page-table entry. `LKPG` also uses it.

For a page in expanded storage, this CPU also applies storage-protection override when it reads the page, and protection from the segment table and the region tables. Hyperion applies the override only to stores.

## Virtual machines

The `interpretive-execution` feature contains `SIE`. A host program, such as the KVM part of Linux, uses it to run a virtual machine. ESA/390 and z/Architecture have the instruction. An ESA/390 host can run S/370 and ESA/390 virtual machines. A z/Architecture host can run ESA/390 and z/Architecture virtual machines.

The host program describes the virtual machine in a state description. `SIE` loads it, and then runs the virtual machine until an event needs the host program. Such an event is an *interception*. The code is in the `interpretive` module:

| Module | Contents |
| --- | --- |
| `descriptor` | The fields of the state description. |
| `mod` | `SIE`: it examines the state description, runs the CPU of the virtual machine, and stores the results. |
| `host` | The connection to the host CPU. It translates the addresses. |
| `interception` | The reasons to stop, and the rules for the instructions. |
| `guest_key` | The storage keys of the virtual machine. |

### The CPU of a virtual machine

A virtual machine has its own `Cpu<A>`, which runs the usual interpreter. Thus an S/370 virtual machine uses the S/370 interpreter, and the host can have a different architecture. The host CPU keeps the last CPU of each architecture, because it takes time to make one.

The absolute addresses of a virtual machine are virtual addresses of the host. Each storage access compares the absolute address with `Cpu::limit`. In a real machine, the limit is the size of main storage. In a virtual machine, it is zero. Then the function `locate_outside` asks the host for the address. Thus the accesses of a real machine need no added test.

If the host has no page at the address, the host gets the program interruption, and the PSW of the virtual machine stays at the instruction. The host program supplies the page, and the virtual machine does the instruction again.

### Rules for instructions

`RULES` in `interception.rs` gives the rule for each instruction that can need the host program. When the CPU of a virtual machine gets its instruction set, a function that applies the rule replaces the function of the instruction. An instruction without a rule has no added work.

To add an instruction that needs the host program, add its mnemonic to the correct group in `RULES`.

### Storage keys

The host program and the virtual machine both use the reference bit and the change bit of a page. If one of them resets the bits, the other must still find them. The CPU saves these bits in the page status table, which is after the page table of the host. This table also has the storage key of a page that is not in main storage. ESA/390 host programs can supply a table with one byte for each page as an alternative.

### Differences from Hyperion

- The instruction `PTF` can tell the virtual machine about a change of the topology, if the host program permits it.
- The CPU reports the functions for virtual machines in the information of the service processor. The KVM part of Linux needs this.
- The channel subsystem does not report the virtualization of adapter interruptions, because that function is not there. Hyperion reports it.

### Limits

These functions are not available:

- Region relocation, which puts many preferred virtual machines in fixed parts of main storage.
- The data spaces of an extended configuration (XC).
- Input and output without the host program: the assists for subchannels, for queued direct I/O, and for adapter interruptions.
- A virtual machine that runs `SIE` itself without the host program. The host program must do the instruction.

### Results

These tests passed on a z/Architecture machine:

- Linux started in QEMU with KVM, in Linux from a kernel file, with one and with two virtual CPUs. The programs in the virtual machine calculated a correct SHA-256 value, started other programs, and then stopped it.
- Most small loops took the same time as in the real machine with address translation. Transactions took 4 to 6 times as long.

## Current limits

- The only machine-check interruption is the one for channel reports.
- The `general`, `control`, `z-architecture`, `relative-immediate` and `long-displacement` features do not contain all of their instructions. Each instruction that is missing causes an operation exception.

## Speed

Use this command to measure the interpreter with small loops. Each loop exercises one group of instructions:

```sh
cargo run --release -p hh-cpu --example speed
```

The first time of each loop is with address translation off. The second time is with address translation on. The third time is also in a virtual machine. To measure only some loops, add a part of their name to the command: `-- basic`.

These are the times of one repetition on a host with an Intel Xeon processor of 2.1 GHz, in nanoseconds with address translation on. The same loops ran in Hyperion on the same host:

| Loop | HyperHyperion | Hyperion |
| --- | --- | --- |
| `basic`, 7 instructions | 43 | 46 |
| `ZAP and AP, 8 bytes` | 86 | 274 |
| `CVB and CVD` | 49 | 71 |
| `LD and ADB` | 26 | 68 |
| `TR, 256 bytes` | 110 | 121 |
| `MVC, 8 bytes` | 21 | 23 |
| `CLC, 256 bytes` | 28 | 31 |
| `MVCL, 4095 bytes` | 76 | 134 |
| `CLCL, 4095 bytes` | 134 | 129 |
| `STM and LM, 15 registers` | 45 | 34 |
