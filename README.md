<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/HyperHyperion/.github/main/profile/logo-dark.svg">
  <img src="https://raw.githubusercontent.com/HyperHyperion/.github/main/profile/logo.svg" alt="HyperHyperion" width="480">
</picture>

# HyperHyperion

HyperHyperion is a mainframe emulator for System/370, ESA/390 and z/Architecture. It is a Rust version of [Hyperion](https://github.com/SDL-Hercules-390/hyperion), and its main goal is to be faster.

## Status

The project is in early development. HyperHyperion can run MVS 3.8j, and it can start Linux on Z from a disk. You can get the [latest build](https://github.com/HyperHyperion/core/releases/tag/latest) for Linux, but it is not a stable release. **Make a copy of your disk images before you use them.**

| Part | Status |
| --- | --- |
| Processor | Most instructions work, in all three architectures |
| Channels | Work |
| Card devices, printers, consoles and 3270 terminals | Work |
| Disks | Disks with tracks and disks with blocks work, with normal and compressed disk images and with shadow files. Two or more emulators can share a disk |
| Tapes | Work with AWS, HET and FakeTape files |
| Configuration files | Hyperion, TOML, YAML and JSON files can be read |
| Operator commands | Most commands work |
| Disk image tools | You can make, examine and copy disk images, read the data sets of MVS disks, and make new disks with data sets from files |
| Tape tools | You can make, list, read, copy and split tape files. You can also exchange files with VM/CMS on a tape |
| The emulator program | Works with a command line |
| Control by other programs | Works. A program with windows that uses it is planned |
| Operating systems | MVS 3.8j (TK4-) runs batch jobs and terminal users (TSO). Linux on Z starts from a disk or from a kernel file, with two processors |
| Virtual machines | Linux on Z can run a second Linux in a virtual machine (KVM) |
| Network devices | LAN adapters (LCS), OSA network cards and channel-to-channel adapters work |
| Communications controllers | The 3705 controller and the 2703 adapter work with VTAM, TCAM, TSO and remote job entry on MVS |

The work on the speed started. Loops of simple, decimal and floating-point instructions are as fast as in Hyperion or faster. Some instructions with storage operands are slower, and are the next goal.

## Documentation

For users:

- [Website](https://hyperhyperion.github.io): the user documentation
- [Running a machine](docs/RUNNING.md): how to start and use the program
- [Configuration](docs/CONFIGURATION.md): the configuration files, and an example in each format
- [Operator commands](docs/OPERATOR.md): how to control a running machine
- [Devices](docs/DEVICES.md): the devices and their options
- [Control interface](docs/CONTROL.md): how a different program can control the emulator
- [Web server](docs/WEB.md): how to use the emulator with a browser
- [Network](docs/NETWORK.md): how to connect a guest to the network

For developers:

- [CPU design](docs/CPU.md)
- [Channel design](docs/CHANNELS.md)
- [Tests](docs/TESTS.md)
- [Builds](docs/BUILDS.md)

## License

HyperHyperion is translated from Hyperion, and uses the same license: the [Q Public License, version 1.0](LICENSE). See the [licensing details](docs/LICENSING.md) for more information.

For license questions, contact [Neo-Desktop](https://github.com/Neo-Desktop) on GitHub.
