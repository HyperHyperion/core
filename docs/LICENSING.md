# Licensing details

## License

HyperHyperion is under the [Q Public License 1.0](../LICENSE) (QPL). The SPDX
identifier is `QPL-1.0`.

HyperHyperion contains Rust code that is translated from Hyperion, a version of
the Hercules emulator. Hyperion is under the QPL. Its
[copyright notice](https://github.com/SDL-Hercules-390/hyperion/blob/master/COPYRIGHT)
names Roger Bowler, Jan Jaeger, and Jay Maynard as the initial developers.

## Translated source files

Put a header at the top of each translated file. The header must contain:

- The SPDX identifier.
- All copyright notices from the original C file, without changes.
- The name of the original C file and its upstream commit.

For example:

```rust
// SPDX-License-Identifier: QPL-1.0
// CPU.C (C) Copyright Roger Bowler, 1994-2012
//       (C) Copyright Jan Jaeger, 1999-2012
//       (C) and others 2013-2023
// Translated to Rust from cpu.c, Hyperion commit <commit>.
```

Do not add the original C files to this repository.

## Cargo manifests

Put this field in the `[package]` section of each `Cargo.toml` file:

```toml
license = "QPL-1.0"
```

## Binary releases

Each binary release must include the `LICENSE` file. It must also tell the user
where to get the complete source code without charge.

## Third-party code

Before you add code or a library from a different project, make sure that its
license permits use with the QPL. Code under the GNU GPL or the GNU AGPL is not
compatible.
