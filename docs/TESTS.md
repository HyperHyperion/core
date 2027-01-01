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

The file `crates/hh-cpu/tests/data/integer.txt` contains approximately 970 instructions with random operands, and the results that Hyperion gave for them. It includes each integer instruction that Hyperion and HyperHyperion both have, except those that need a special test program. The test `hyperion.rs` executes each instruction and compares the registers, the condition code, the storage and the exceptions.

The results are different from Hyperion for these conditions. In each of them, Hyperion does not do what the Principles of Operation tells it to do:

| Instruction | Condition | Hyperion |
| --- | --- | --- |
| `SLA`, `SLAK` | The shift count is more than 31. | Shifts by the count minus 32. |
| `RISBHG`, `RISBLG` | The first bit number is more than the last bit number. | Also changes the other half of the register. |

The file does not contain these conditions.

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
