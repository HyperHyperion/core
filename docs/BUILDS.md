# Latest builds

Each merge to `main` runs the full test suite. If the tests pass, the `Package`
job in [`ci.yml`](../.github/workflows/ci.yml) makes one archive for each target:

| Target | Computer |
| --- | --- |
| `x86_64-unknown-linux-gnu` | Linux on a 64-bit Intel or AMD processor |
| `aarch64-unknown-linux-gnu` | Linux on a 64-bit Arm processor |

The builds use Ubuntu 24.04. Thus they need glibc 2.39 or a later version.

## Download

The `Publish` job puts the archives in the
[latest build](https://github.com/HyperHyperion/core/releases/tag/latest), which
is a pre-release. Each merge replaces the files, but the addresses stay the same.
`SHA256SUMS` contains the checksums.

## Contents

[`package.py`](../scripts/package.py) makes an archive. It finds the programs in
the workspace automatically. If there are no programs for users, it makes no
archive.

An archive contains:

- Each program for users.
- The `LICENSE` file.
- `SOURCE.txt`, which gives the commit and the address of the source code.

To make an archive on your computer, use this command:

```sh
python3 scripts/package.py x86_64-unknown-linux-gnu dist
```

## Keep a developer tool out

Put this in the `Cargo.toml` file of a program that is not for users:

```toml
[package.metadata.release]
ship = false
```

## Add a target

Add a line to the matrix of the `Package` job. Give the Rust target and a runner
that has the same processor type and operating system.

## Third-party libraries

The crates `hh-storage`, `hh-host` and `hh-crypto` use third-party libraries. Their licenses
permit use in this project, but some of them make it necessary to include the
license text. Before the first program for users, change `package.py` to add
these texts to the archive.
