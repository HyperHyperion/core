# Devices

This document tells you which devices HyperHyperion has, how to configure them, and how to add a device type.

## Card readers: 1442, 2501 and 3505

The first argument is the file with the cards, or `*` for an empty card reader. You can add more files.

| Argument | Function |
| --- | --- |
| `ascii` | Each line of the file is one card. |
| `ebcdic` | The file has cards of 80 EBCDIC bytes. |
| `multifile` | Read all files as one deck of cards. |
| `eof` | Report the end of a file as the end of the cards. |
| `intrq` | At the end of a file, tell the program to wait for the operator. This is the default. |
| `trunc` | Ignore the characters after column 80. |
| `autopad` | Fill the last card with zeros if it is not complete. |
| `sockdev` | Read from a socket. The first argument is the address. |

If the configuration does not have `ascii` or `ebcdic`, the card reader examines the first 160 bytes of each file. For a socket, the default is `ascii`.

## Card punch: 3525

The first argument is the file for the cards.

| Argument | Function |
| --- | --- |
| `ascii` | Write each card as one line of text. |
| `ebcdic` | Write 80 EBCDIC bytes for each card. This is the default. |
| `crlf` | Put a carriage return before each line feed. |
| `append` | Keep the old data in the file. |
| `sockdev` | Write to a socket. The first argument is the address. |

## Printers: 1403, 3203 and 3211

The first argument is the file for the text. If it starts with `|`, the remaining part is a command of the host that reads the text.

| Argument | Printers | Function |
| --- | --- | --- |
| `crlf` | All | Put a carriage return at the end of each line. |
| `append` | All | Keep the old data in the file. |
| `sockdev` | All | Write to a socket. The first argument is the address. |
| `lpp=66` | All | The number of lines in a page. |
| `lpi=6` | All | The number of lines in an inch, 6 or 8. |
| `cctape=` | 1403 | The paper tape for the carriage control. |
| `fcb=` | 3203, 3211 | The forms control buffer. |
| `index=` | 3203, 3211 | The number of columns to move each line, from -31 to 31. The 3203 ignores it. |

The value of `cctape` or `fcb` can be the name of a form: `legacy`, `fcb2std2`, `fcb2id1` or `hardware`. It can also be a list of channels:

- `cctape=(1=1,7=2,63=(9,12))`: the line, then its channels
- `fcb=1:1,2:7`: the channel, then its line
- `fcb=66010713192531374363495561`: the number of lines, then the line of each channel

## Console typewriters: 1052-C and 3215-C

The operator uses this console in the same window as the commands of the emulator. The first argument is the text that the operator types before a line for this console. The argument `noprompt` removes the message that tells the operator to type a line.

## Sockets

The address of a socket is a port, `host:port`, or the path of a Unix socket. If the address is only a port, all computers on the network can connect to it. Use `127.0.0.1:port` to permit only programs on the same computer.

A device has one client at a time. Other clients wait until the first one closes its connection. For a card reader, each connection is one deck of cards.

## Crates

| Crate | Contents |
| --- | --- |
| `hh-text` | The code pages, which convert characters between the guest and the host. |
| `hh-devices` | The devices. They know files and cards, but not channels. |
| `hh-controllers` | The control units. They do the channel commands with the devices. |
| `hh-host` | Sockets and programs of the host. |

Thus a test can use a device without a channel program, and two control units can use the same device.

`hh_controllers::create` makes a device from the text of a configuration. The result has two sides:

- `unit` is the side for the channel. Give it to `ChannelSubsystem::attach`.
- `panel` is the side for the operator. It can describe, start and stop the device while a channel program uses it.

## How to add a device type

1. Add the device to `hh-devices`, if none of the devices there is correct.
2. Make a module in `hh-controllers` with a control unit. [Channel design](CHANNELS.md) tells how a control unit operates.
3. Make a type that implements `DeviceType`. It reads the arguments and makes the device.
4. Make a type that implements `Panel`.
5. Add a Cargo feature for the device type, and add the type to `DEVICE_TYPES` in `lib.rs`.

## Differences from Hyperion

- Hyperion puts the standard forms in incorrect positions of the forms control buffer. Thus a 3203 or 3211 cannot skip to most channels until the program loads a form, or the configuration gives a list of channels. HyperHyperion uses the correct positions.
- A new printer reports channels 9 and 12. In Hyperion it does this only after the configuration or the program selects a form.
- A skip command that is not after a printed line does not move the paper if the paper is at the channel. In Hyperion it moves the paper if a different line has the same channel.
- If a printer does not accept a command, the status is always only a unit check. In Hyperion, the status for some commands that the printer does not have also includes channel end and device end.
- A line that is too long is one card with an error. In Hyperion, the next read command gets the remaining part of the line.
- With `multifile`, the card reader finds the format of each file. Hyperion uses the format of the first file for all files.
- If a socket device has a client, Hyperion rejects other clients. HyperHyperion lets them wait.
- The port of a socket must be a number. Hyperion also accepts the name of a service.
