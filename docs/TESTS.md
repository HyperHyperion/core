# Tests

This document tells you how to run the tests and how to add more Hyperion test scripts.

## Types of tests

| Tests | Place | Contents |
| --- | --- | --- |
| Rust tests | `crates/*/src` and `crates/*/tests` | Tests of each crate. |
| Hyperion test scripts | The Hyperion repository | Guest programs with known results. |

Use this command to run the Rust tests:

```sh
cargo test
```

## Results from Hyperion

The directory `crates/hh-cpu/tests/data` contains instructions with random operands, and the results that Hyperion gave for them:

| File | Contents |
| --- | --- |
| `decimal.txt` | Approximately 360 decimal instructions. |
| `binary_float.txt` | Approximately 640 binary floating-point instructions. |
| `decimal_float.txt` | Approximately 420 decimal floating-point instructions. |
| `hexadecimal_float.txt` | Approximately 470 hexadecimal floating-point instructions. |
| `integer.txt` | Approximately 970 integer instructions. |
| `characters.txt` | Approximately 220 instructions that convert, move, compare and pack characters. |
| `vector_decimal.txt` | Approximately 630 vector instructions for packed decimal numbers and neural networks. |
| `vector_float.txt` | Approximately 580 vector floating-point instructions. |
| `vector.txt` | Approximately 640 integer vector instructions. |
| `locked.txt` | 100 `PLO` and `CSST` instructions. |
| `sort.txt` | 50 `CFC` and `UPT` instructions. |

The file `decimal_rules.txt` in the same directory is different. It contains 200 decimal floating-point instructions with random masks. Hyperion ignores some of these masks. Thus a separate program calculated each result with exact fractions, as the Principles of Operation tells, and confirmed it.

The files do not include instructions that need a special test program or a large table in storage. The test `hyperion.rs` executes each instruction and compares the registers, the condition code, the storage and the exceptions.

The results are different from Hyperion for these conditions. In each of them, Hyperion does not do what the Principles of Operation tells it to do:

| Instruction | Condition | Hyperion |
| --- | --- | --- |
| `SLA`, `SLAK` | The shift count is more than 31. | Shifts by the count minus 32. |
| `RISBHG`, `RISBLG` | The first bit number is more than the last bit number. | Also changes the other half of the register. |
| `CU12`, `CU21` | The mask turns on the full examination. | Accepts some incorrect characters that start with `EF`, and rejects the low surrogates `DF01` to `DFFF`. |
| `ED`, `EDMK` | A source digit is not valid, and all source bytes are in one page. | Changes the first part of the pattern before the data exception. |
| `CU24` | The source contains a surrogate pair. | Reads the high surrogate again in the place of the low surrogate. |
| `CU41` | The character is from `80` to `7FF`, or from `DC00` to `DCFF`. | Writes incorrect bytes, or stops with condition code 2. |

The two programs can also process a different number of bytes before they set condition code 3. The Principles of Operation permits this.

The files do not contain these conditions.

`CMPSC` has its own tests in `compression.rs`, because it needs a large dictionary. If the dictionary is not correct, both programs cause a data exception. But HyperHyperion updates the registers only for the complete symbols, and Hyperion can also include a part of the next symbol.

### Address translation

Random programs with address translation were also compared with Hyperion: approximately 17,000 instructions with random translation tables, access lists, address-space tables, linkage stacks and control registers. They are not in this repository, because each comparison needs a full image of main storage. `translation.rs` and `cross_memory.rs` contain tests of the same functions.

Each program in `cross_memory.rs`, `translation.rs` and `tracing.rs` was also run on Hyperion with the same main storage and registers. The results are the same, except for the differences that are in [CPU.md](CPU.md) and in the tables of this page.

The results are different from Hyperion for these conditions:

| Condition | Hyperion | HyperHyperion |
| --- | --- | --- |
| The two operands of an instruction, or the two pages of an operand, cause different exceptions. | Can report the other exception. | Examines the operands in the sequence of the instruction. |
| `CLC` or `MVC` continues in an invalid page, but the result does not depend on it. | Can complete the instruction. | Causes an exception. |
| S/370 with pages of 2K: an operand goes across the first 2K of a 4K block. | Does not examine the second page. | Examines each page. |
| A store through an access-list entry that permits only fetches. | Permits it in some conditions. | Always causes a protection exception. |
| `IDTE` for a region-first table. | Uses an incorrect mask for the index. | Uses all bits of the index. |
| An access exception outside the access-register mode. | Can store an access-register number that an earlier exception left. | Stores zero. |
| `MVCOS`: an access-register number in the interruption data. | Also sets a bit that is not part of the number. | Stores the number. |
| `MVCOS`: the second page of an operand is not available. | Moves the bytes in the first page before the exception. | Moves no bytes. |
| `BSG` in the 64-bit address mode. | Sets an incorrect address mode in the PSW. | Does not change the address mode. |
| `PT` from the 24-bit to the 31-bit address mode. | Uses only 24 bits of the address. | Uses 31 bits of the address. |
| S/370: the bit that requests an interruption for a change of the address space. | Examines the bit that ESA/390 uses. | Examines bit 31 of the designation. |
| A new entry in the linkage stack: fields that the architecture does not use. | Does not change them. | Stores zeros. |

## Hyperion test scripts

Hyperion has a large set of test scripts. The `hh-qa` command runs them on HyperHyperion. The scripts are not in this repository. Thus you must get them first.

1. Get Hyperion:

   ```sh
   git clone https://github.com/SDL-Hercules-390/hyperion
   git -C hyperion checkout e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27
   ```

2. Run all scripts:

   ```sh
   cargo run --release -p hh-qa -- hyperion/tests
   ```

3. To run only some scripts, add their names:

   ```sh
   cargo run --release -p hh-qa -- hyperion/tests mhi agf
   ```

The command shows the first five incorrect results of a script. To show all of them, add `--all`.

The command shows one of these results for each script:

| Result | Meaning |
| --- | --- |
| `PASS` | All results are correct. |
| `FAIL` | A result is not correct. Frequently, the cause is an instruction that is missing. |
| `UNSUPPORTED` | The script uses a command or a function that is missing. |

If the guest program sends messages to the operator, the next failure shows them. Some programs send a message and do no tests if a facility is missing. This is a failure.

## The list of scripts that must pass

The file `crates/hh-qa/passing.txt` contains the scripts that must pass. CI runs all scripts and compares the results with this list. CI fails in these conditions:

- A script in the list does not pass.
- A script passes, but it is not in the list. Add it to the list.

Use this command to make the same comparison:

```sh
cargo run --release -p hh-qa -- --expect crates/hh-qa/passing.txt hyperion/tests
```

Some of the performance scripts pass, but they do not prove that the instruction operates. Unless you change the guest program, it stops before the measurement.

## Differences from Hyperion

- `hh-qa` examines the results directly. Hyperion writes them to a log, and a Rexx program examines the log.
- `hh-qa` makes a new machine for each script. Hyperion uses one machine for all scripts.
- `hh-qa` runs many scripts at the same time.
- The minimum time limit for a guest program is 2 seconds.
