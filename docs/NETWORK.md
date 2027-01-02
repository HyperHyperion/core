# Network adapters

This document tells you how HyperHyperion connects a guest to the network of the host, and which drivers Windows needs.

The guest devices CTCI and LCS use these adapters. [Devices](DEVICES.md) tells you how to configure them. The device OSA is not available yet.

## Types of adapters

The module `network` of the crate `hh-host` opens a virtual network adapter on the host. There are two types:

| Type | Data | Guest devices | Linux driver | Windows driver |
| --- | --- | --- | --- | --- |
| `Layer::Ip` (TUN) | IP packets | CTC, and OSA in layer 3 mode | In the kernel | Wintun |
| `Layer::Ethernet` (TAP) | Ethernet frames | LCS, and OSA in layer 2 mode | In the kernel | TAP-Windows |

The library [tun-rs](https://crates.io/crates/tun-rs) operates the drivers, and [route_manager](https://crates.io/crates/route_manager) makes the routes of the host. All hosts use the same interface, `Adapter`.

## Prepare a Windows host

HyperHyperion must run as an administrator, because it makes network adapters.

For IP packets:

1. Get Wintun from [wintun.net](https://www.wintun.net).
2. Put the `wintun.dll` file for your processor type in the directory of the HyperHyperion program.

HyperHyperion does not look for `wintun.dll` in other directories. Thus a different user cannot give it an incorrect file.

For Ethernet frames, install the TAP-Windows driver. Get the [installer](https://build.openvpn.net/downloads/releases/tap-windows-9.24.7-I601-Win10.exe) from OpenVPN.

## Prepare a Linux host

The kernel contains the driver. HyperHyperion needs the `CAP_NET_ADMIN` capability and the file `/dev/net/tun`.

## Connect the guest to the local network

An adapter connects the guest to the host only. To connect the guest to other computers, do one of these steps:

- Route: turn on IP forwarding or NAT on the host. This operates with the two types of adapters.
- Bridge: make a bridge between the TAP adapter and the physical adapter. Many Wi-Fi adapters do not permit this.

## Adapters that stay on the host

If the name in the configuration does not exist, HyperHyperion makes the adapter and deletes it at the end. If the name exists, HyperHyperion uses that adapter and does not delete it. Thus you can make a TAP adapter one time and keep its bridge.

## Why not Npcap

Hyperion on Windows uses CTCI-WIN, which needs a packet capture driver such as Npcap. HyperHyperion does not use this method:

| Driver | License | Can we include it in a build? |
| --- | --- | --- |
| Npcap | Its own [license](https://github.com/nmap/npcap/blob/master/LICENSE): five computers for each user without charge | No, not without a special agreement |
| Wintun | Its own [license](https://git.zx2c4.com/wintun/tree/prebuilt-binaries-license.txt) for the DLL | Yes, with a program that uses only its public interface |
| TAP-Windows | [GPL 2](https://github.com/OpenVPN/tap-windows6/blob/master/COPYING) | Do not include it. The user installs it |

Also, Npcap captures data on a physical adapter. It does not make an adapter.

HyperHyperion contains no code from TAP-Windows. It uses the driver through the interface of Windows.

## Tests

The network tests open real adapters. Thus a usual test run ignores them. To run them on Linux, use this command:

```sh
CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="sudo -E" cargo test -p hh-host --test network -- --ignored
```

On Windows, the [`Test (Windows)`](../.github/workflows/ci.yml) job shows how to install the drivers and run the tests.

To measure the speed of the adapters, use this command as an administrator:

```sh
cargo run --release -p hh-host --example receive_rate
```

These are results on the computers that run CI on Windows, for packets of 1500 bytes from the host:

| Driver | Wait first | Read first |
| --- | --- | --- |
| Wintun | 39,000 packets each second | 73,000 packets each second |
| TAP-Windows | 12,000 packets each second | 12,000 packets each second |

Thus `Adapter::receive` reads first, and waits only if there is no data. On Linux, the two methods have approximately the same speed.
