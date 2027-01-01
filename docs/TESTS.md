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
| `integer.txt` | Approximately 970 integer instructions. |
| `characters.txt` | Approximately 220 instructions that convert, move, compare and pack characters. |
| `locked.txt` | 100 `PLO` and `CSST` instructions. |
| `sort.txt` | 50 `CFC` and `UPT` instructions. |

The files do not include instructions that need a special test program or a large table in storage. The test `hyperion.rs` executes each instruction and compares the registers, the condition code, the storage and the exceptions.

The results are different from Hyperion for these conditions. In each of them, Hyperion does not do what the Principles of Operation tells it to do:

| Instruction | Condition | Hyperion |
| --- | --- | --- |
| `SLA`, `SLAK` | The shift count is more than 31. | Shifts by the count minus 32. |
| `RISBHG`, `RISBLG` | The first bit number is more than the last bit number. | Also changes the other half of the register. |
| `CU12`, `CU21` | The mask turns on the full examination. | Accepts some incorrect characters that start with `EF`, and rejects the low surrogates `DF01` to `DFFF`. |
| `CU24` | The source contains a surrogate pair. | Reads the high surrogate again in the place of the low surrogate. |
| `CU41` | The character is from `80` to `7FF`, or from `DC00` to `DCFF`. | Writes incorrect bytes, or stops with condition code 2. |

The two programs can also process a different number of bytes before they set condition code 3. The Principles of Operation permits this.

The files do not contain these conditions.

`CMPSC` has its own tests in `compression.rs`, because it needs a large dictionary. If the dictionary is not correct, both programs cause a data exception. But HyperHyperion updates the registers only for the complete symbols, and Hyperion can also include a part of the next symbol.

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

The command shows one of these results for each script:

| Result | Meaning |
| --- | --- |
| `PASS` | All results are correct. |
| `FAIL` | A result is not correct. Frequently, the cause is an instruction that is missing. |
| `UNSUPPORTED` | The script uses a command or a function that is missing. |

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
