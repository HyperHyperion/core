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

## Disks: 2305, 2311, 2314, 3330, 3340, 3350, 3375, 3380, 3390 and 9345

The first argument is the file with the disk image. HyperHyperion uses the same images as Hyperion. The start of the file shows if the image is compressed.

| Argument | Function |
| --- | --- |
| `readonly`, `rdonly` or `ro` | The program cannot write. |
| `fakewrite`, `fakewrt` or `fw` | The program can write, but the file does not change. Put `readonly` before this argument. |
| `cu=3990-6` | The type of the control unit. |
| `ser=000000012345` | The serial number, which has 12 digits. |
| `sf=shadow/disk_1.sha` | The name of the shadow files of a compressed image. |

The control unit can be `2105`, `2107`, `2314`, `2835`, `2841`, `3830`, `3880`, `3880-1`, `3880-3`, `3990`, `3990-2`, `3990-3`, `3990-6`, `9343` or `9343-0`. If the configuration does not have this argument, the disk type selects the control unit.

The arguments `lazywrite`, `nolazywrite`, `fulltrackio`, `nofulltrackio` and their short forms have no effect. A disk always reads a full track, and writes only the bytes that the program changes.

A large disk can have more than one file. The last character before the first dot in the file name is then `1` for the first file, `2` for the second file, and so on. After `9`, the names continue with `A`. Give only the name of the first file.

## Disks with blocks: 0671, 3310, 3370, 9313, 9332, 9335 and 9336

These disks have blocks of 512 bytes, and not tracks. The first argument is the file with the disk image. An image that is not compressed contains only the blocks. On Linux, it can also be a real disk, such as `/dev/sdb`.

| Argument | Function |
| --- | --- |
| The first number after the file, such as `1000` | The number of blocks in the file before the disk. |
| The second number after the file, such as `20000` or `*` | The number of blocks of the disk. With `*`, the disk uses the rest of the file. |
| `readonly`, `fakewrite` and `sf=` | The same as for the disks with tracks. |
| `cu=` | No effect. |

An image that is not compressed can have the two numbers, but no shadow files. A compressed image can have shadow files, but not the numbers. The number of blocks selects the model of the disk.

This is an example:

```text
0300 9336 dasd/work.fba
0301 3370 dasd/vmres.cfba sf=shadow/vmres_1.sha
```

### Compressed images and shadow files

This section applies to the disks with tracks and to the disks with blocks.

A compressed image contains only the used part of each track, and no data for an empty track. The compression method is `zlib`, `bzip2` or none. An image with 64-bit positions can be larger than 4 GB. A different thread compresses and writes the tracks. Thus the program does not wait for this. The file is complete when the disk is detached or the emulator stops.

A shadow file contains only the changes of a compressed image. If the emulator cannot write to the image, it makes a shadow file, and the program can write to the disk. This occurs if the configuration has `ro`, or if the host does not permit changes. Use this to keep an image as it is, or to use one image for many systems.

The character before the last dot in the name of the shadow file is the position of the file, from `1` to `8`. The emulator opens all shadow files that exist, and changes only the last one.

### Disks that more than one emulator uses

One emulator has the files of a disk. It can give the disk to other emulators, on the same computer or on a different one. Each of them can be HyperHyperion or Hyperion.

**CAUTION: each client that can connect to the port can read and change all disks of the machine. There is no password, and the data are not encrypted.** Use the address `127.0.0.1` for emulators on the same computer. For a connection between two computers, use a tunnel, such as SSH.

The emulator with the files has the statement `SHRDPORT`. All its disks are then available:

```text
SHRDPORT 127.0.0.1:3990
0190 3390 dasd/shared.cckd
```

The other emulators have the address in place of the file:

```text
0290 3390 127.0.0.1:3990:0190
```

The address has the computer, the port and the device number of the disk on the other emulator. The usual port is 3990, and the usual device number is that of the new device. Without a colon, the address must be `localhost` or an address of the Internet Protocol, such as `10.0.0.1`. A file with the same name has the priority.

| Argument | Function |
| --- | --- |
| `comp=3` | Compress the data for the network. The levels are `1` to `9`, and a high level needs more time. |
| `readonly`, `fakewrite`, `ser=` | These are the same as for a disk with a file. |
| `cu=` | It must be the control unit of the disk on the other emulator. |

If the other emulator does not answer when a device attaches, the operator receives a message. The system tries again each 5 seconds, until it is successful or the operator detaches the device.

Only one system at a time has the disk. It has the disk during a channel program, or until it releases a reserved disk. The channel programs of the other systems wait.

If the connection ends, a channel program tries to connect again for approximately 10 seconds. After that, the program gets an equipment check. It also gets an equipment check if the disk was reserved, because a different system could then change the disk.

Each disk can have 8 clients. The programs must use `RESERVE` and `RELEASE` correctly to keep their data correct, as with real disks.

## Tapes: 3410, 3411, 3420, 3422, 3430, 3480, 3490, 3590, 8809, 9347 and 9348

The first argument is the file with the tape, or `*` for an empty drive. If the file does not exist, HyperHyperion makes an empty tape. The command `devinit` puts a different tape into the drive.

HyperHyperion uses the same files as Hyperion. The start of the file shows its format. For a new file, the extension of the name selects the format.

| Extension | Format |
| --- | --- |
| `.aws` or a different one | AWS, without compression |
| `.het` | HET, which is AWS with compressed blocks |
| `.fkt` | FakeTape, which Flex-ES uses |
| `.tdf` | A list of files in the format of Optical Media Attach. The program can only read it. |

| Argument | Function |
| --- | --- |
| `readonly=1`, `ro` or `noring` | The program cannot write. |
| `readonly=0`, `rw` or `ring` | The program can write. This is the default. |
| `compress=0` or `idrc=0` | Do not compress new blocks. |
| `method=1` or `method=2` | Compress new blocks with `zlib` or `bzip2`. The default is `zlib` for a HET file. |
| `level=4` | The level of the compression, from 1 to 9. |
| `chunksize=65535` | The largest part of a block that has its own header, from 4096 to 65535. |
| `awstape` | Write a file that programs for the original AWS format can read: no compression, and parts of 4096 bytes. |
| `maxsize=200M` | The length of the tape. The unit can be `K`, `M`, `G` or `T`. The default is a tape without an end. |
| `maxsizeK=200000` or `maxsizeM=200` | The same, with the unit in the name. |
| `eotmargin=128K` | The distance from the end at which the drive tells the program that the end is near. |
| `strictsize=1` | The file never becomes longer than `maxsize`. Without this argument, a drive can complete the last block. |

The arguments `deonirq` and `noautomount` have no effect.

### The automatic loader

If the first argument is `@` and the name of a file, the drive has an automatic loader. Each line of the file has the name of a tape and its arguments. If a line starts with `*`, its arguments are for all tapes. When the program unloads a tape, the drive gets the next one.

```
* readonly=1
tapes/one.het
tapes/two.aws
```

### The display

The drives 3480, 3490 and 3590 have a display with eight characters. If the program changes its text, the operator gets a message. The command `devlist` also shows the text, the position of the tape and the last error of the host.

## Console typewriters: 1052-C and 3215-C

The operator uses this console in the same window as the commands of the emulator. The first argument is the text that the operator types before a line for this console. The argument `noprompt` removes the message that tells the operator to type a line.

## Terminals: 3270, 3287, 1052 and 3215

The operators and the users connect to these devices with a terminal program that uses the Telnet protocol. For the 3270 display and the 3287 printer, use a TN3270 program such as x3270 or c3270. For the 1052 and 3215 typewriters, use a Telnet program.

All terminals use the same address, which is usually port 3270. The type of the terminal program selects the type of the device. The client gets the first device that has no other client.

| Argument | Function |
| --- | --- |
| `noprompt` | 1052 and 3215: remove the message that tells the operator to type a line. It must be the first argument. |
| group | A name of 1 to 8 letters and digits. Only clients that ask for this group get the device. Use `*` for no group. |
| address | The address of the client that can use the device. |
| mask | The bits of the address that must be the same. |

For example, `3270 TSO 192.168.1.0 255.255.255.0` permits only clients of one network that ask for the group `TSO`.

A client can add a group or a device number to the type of its terminal, after the character `@`. For example, `IBM-3278-2@TSO` asks for the group, and `IBM-3278-2@0C0` asks for device 00C0. In x3270, put this text before the address: `TSO@localhost:3270`.

### Logo

A display shows a logo until a program uses it. Each line of a logo file is text or an order:

| Order | Function |
| --- | --- |
| `@SBA 2,10` | Go to a line and a column. The first line and the first column have the number 0. |
| `@SF HP` | Start a field. `H` is bright, `P` is protected, and `I` is for input. |
| `@NL` | Go to the next line. |
| `@ALIGN` | Put each text at the `LEFT`, the `RIGHT` or the `CENTER` of a new line. `NONE` ends this. |

The text can have symbols, such as `$(HOSTNAME)` or `$(CCUU)`. The symbols `CCUU`, `CUU`, `CSS` and `SUBCHAN` contain the numbers of the terminal.

## Channel-to-channel adapters for TCP/IP: CTCI and CTCT

The type CTCI connects the program to the network of the host. It is a group of two devices: the program reads from the first one and writes to the second one. Thus the configuration has two device numbers:

```
0E20.2 CTCI 192.168.200.2 192.168.200.1
```

The first address is for the program, and the second one is for the host. HyperHyperion makes a network adapter with these addresses. [Network adapters](NETWORK.md) tells you how to prepare the host.

| Argument | Function |
| --- | --- |
| `-t 1500` or `--mtu=1500` | The largest number of bytes in a packet. |
| `-s 255.255.255.0` or `--netmask=255.255.255.0` | The network mask. The default is a network with only two computers. |
| `-x tun5` or `--if=tun5` | The name of the adapter on the host. |

If you prepared an adapter on the host, give only its name: `0E20.2 CTCI tun5`. HyperHyperion then does not change its addresses and its state.

HyperHyperion ignores the options `-n`, `-d`, `-k`, `-i` and `-m`, which are for the drivers that Hyperion uses.

The type CTCT connects the program to a different emulator, which can be Hyperion. It is one device:

```
0E40 CTCT 3088 192.168.1.20 3089 1500
```

The arguments are the port of this side, the address of the other side, its port, and the largest number of bytes in a packet. The two emulators can start in any sequence. The packets are not encrypted. Thus use this type only in a network that you trust.

You can also write these types as `3088 CTCI` and `3088 CTCT`.

## Channel-to-channel adapters between two machines: CTCE

The type CTCE operates in the same way as a real adapter: the commands of one program wait for the commands of the program on the other side. Thus the two programs can send all types of data. The other emulator can be Hyperion.

To connect two machines, write this on the first one, whose address is 192.168.1.20:

```
0E40.2 CTCE 0E40=192.168.1.30
```

And write this on the second one:

```
0E40.2 CTCE 0E40=192.168.1.20
```

The full form of the arguments is:

`[port] [[device]=]address [port] [buffer] [smallest] [ATTNDELAY milliseconds] [FICON]`

| Argument | Function |
| --- | --- |
| First port | The port at which this side waits. The usual port is 3088. Many devices can use the same port. |
| Device | The number of the device on the other side. If a statement has more than one device, this is the number for the first one. A number less than 100 contains the bits that are different on the other side. For example, `1=` connects 0E40 to 0E41, and 0E41 to 0E40. |
| Address | The address of the other side. |
| Second port | The port at which the other side waits. It can be absent if the statement has a device and an equal sign. Then it is 3088. |
| Buffer | The size of the buffer, 62552 to 65536. A command can write 16 bytes less. The usual size is 62552. |
| Smallest | The smallest number of bytes in a message. The usual number is 16. |
| `ATTNDELAY` | The time before the program gets the status "attention", less than 1000 milliseconds. Use 200 for VTAM 3 on VM/SP. |
| `FICON` | The program sees a FICON adapter, which starts in the extended mode. |

With the driver `ctcm` of Linux, connect the device that reads to the device that writes on the other side. Use `1=` for this.

The two emulators can start in any sequence. If a connection ends, the adapter connects again. The data are not encrypted. Thus use this type only in a network that you trust.

## LAN adapters: LCS

The type LCS (LAN Channel Station) connects the program to a network with Ethernet frames. Thus it is not only for the Internet Protocol. The program uses two devices for one connection:

```
0E20.2 LCS 192.168.200.2
```

HyperHyperion makes a network adapter on the host. The address is for the program. It is optional:

- With an address, the program gets only the frames for this address, and the host gets a route to it.
- Without an address, the program gets all frames. Use this if a bridge connects the adapter to a network.

HyperHyperion does not give the host an address on this network. Give it an address with the tools of the host, or prepare an adapter. [Network adapters](NETWORK.md) tells you how to prepare the host.

| Argument | Function |
| --- | --- |
| `-x tap5` or `--if=tap5` | The name of the adapter on the host. |
| `-m 02:00:00:00:00:10` or `--mac=02:00:00:00:00:10` | The Ethernet address of the host. The last byte of the address of the program is one larger. The first byte of the address must be private, such as 02. |
| `-o lcs.oat` or `--oat=lcs.oat` | A file with a table of connections. |

If you prepared an adapter on the host, give only its name: `0E20.2 LCS tap5`. HyperHyperion then does not change its addresses and its state.

HyperHyperion ignores the options `-n`, `-s`, `-t`, `-d`, `-k`, `-i` and `-w`, which are for the drivers and the messages of Hyperion.

An adapter can have more than one connection, and four ports. Each port is one network adapter on the host. Write this in a file:

```
* Device  Mode  Port  Role  Address
0E20      IP    0     PRI   172.21.3.32
0E22      IP    0     NO    172.21.3.33
0E24      IP    1     SEC
HWADD     1     02:00:FE:DF:00:43
ROUTE     0     172.21.4.0  255.255.255.0
```

Then give the file to all devices of the table: `0E20.6 LCS -o lcs.oat`.

- The connection with the role `PRI` gets the frames that are for no other connection of its port. `SEC` replaces it if the program does not use it. `NO` is the default.
- `HWADD` gives the Ethernet address of the host on a port.
- `ROUTE` tells the host that it can find a network through a port.

### Systems Network Architecture

The option `-e SNA` selects the mode for Systems Network Architecture (SNA). VTAM uses this mode for an external communication adapter (XCA). The program uses only one device, and no IP address:

```
0E20 LCS -e SNA
```

In a file with connections, write only the port: `0E26 SNA 0`. Connections with the modes IP and SNA can use the same port. The program gets the frames that are for the Ethernet address of the adapter.

## Network cards: OSA

The type OSA (Open Systems Adapter) is the network card of newer machines. It moves the packets through queues in main storage, without a channel program for each packet. The names QETH and OSD select the same type. The program uses three devices for one card:

```
0E20.3 OSA ipaddr 10.99.0.1/24
```

HyperHyperion makes a network adapter on the host when the program selects one of these modes:

- In layer 2 mode, the program sends Ethernet frames, and can use all protocols.
- In layer 3 mode, the program sends IP packets, and the card gets only the packets for the addresses that the program registers.

With Linux, the value of `layer2` of the device group selects the mode. The configuration of the card is the same for the two modes.

Each option is a word, and its value is the next argument. All options are optional.

| Option | Function |
| --- | --- |
| `ipaddr 10.99.0.1/24` | The IPv4 address of the host on this network. Without a prefix length, there is only one address in the network. |
| `netmask 255.255.255.0` | The mask of the network, if `ipaddr` has no prefix length. |
| `ipaddr6 fd00::1/64` | The IPv6 address of the host on this network. |
| `hwaddr 02:00:00:00:00:10` | The Ethernet address that the card gives to the program. The address must be private, such as an address with the first byte 02. |
| `mtu 1500` | The length of the longest packet, 60 or more. |
| `ifname tap5` | The name of the adapter on the host. |
| `chpid F0` | The identifier of the channel path that the card tells the program. The default is the first byte of the device number. |

If you prepared an adapter on the host, give only its name: `0E20.3 OSA ifname tap5`. HyperHyperion then does not change its addresses and its state.

In layer 3 mode, the host also gets a route to an address of the program that is not in the network of the host.

HyperHyperion ignores the option `iface`, which selects the driver of Hyperion, and the options for debug messages.

## Communications controllers: 3705

This device is a controller 3705 with its control program. It uses Systems Network Architecture (SNA). Access methods such as VTAM and TCAM use it to connect terminals at a distance. The controller has one terminal:

```
0660 3705 lport=37051 locncpnm=N07 rmtncpnm=N08 unitsz=252 ackspeed=1000
```

A person connects to the port with a TN3270 program or with a Telnet program. The controller then calls the access method, and the access method connects the terminal to an application. If the person ends the connection, the access method gets a message. If the access method ends the session with the terminal, the controller ends the connection. The next person waits until the first one goes away.

Two controllers are in the network: the local one is on the channel, and the remote one has the terminal. The definitions in the access method must have the same names, subareas and identification as the configuration.

| Argument | Function |
| --- | --- |
| `lport=37051` | The port for the terminal. This argument is necessary. |
| `lhost=127.0.0.1` | The address of the host that the port uses. The default is all addresses. |
| `locncpnm=MHP3705` | The name of the control program in the local controller. |
| `rmtncpnm=MHPRMT1` | The name of the control program in the remote controller. |
| `locsuba=7` | The subarea of the local controller, from 1 to 31. |
| `rmtsuba=8` | The subarea of the remote controller, from 1 to 31. |
| `idblk=017` | The type of the terminal unit, as three hexadecimal digits. |
| `idnum=00017` | The number of the terminal unit, as five hexadecimal digits. |
| `unitsz=256` | The size of the blocks that the access method reads. It must agree with the definition there. Use 252 for TCAM, and also for VTAM. |
| `ackspeed=0` | The speed at which the controller asks the program to read. 0 is a slow method that all programs accept. VTAM also accepts `ackspeed=1000`, which is much faster. |
| `emu3791=yes` | The device is a controller 3791 on the channel. It has no remote controller, and it does not call. |
| `debug=yes` | Show each message of the program and of the controller to the operator. |

## Communication lines: 2703

This device is one line of the communication adapter 2703. The program itself does the protocol of the line. Thus the line can have different terminals and computers at its other end:

```
0680 2703 dial=in lport=33351 lnctl=tele2 uctrans=yes term=tty skip=88C9DF
0688 2703 dial=in lport=27411 lnctl=ibm1 term=2741 skip=5EDE code=corr
0670 2703 dial=in lport=37801 lnctl=bsc
```

The first two lines have a typewriter terminal. A person connects to the port with a Telnet program. The third line has the protocol Binary Synchronous Communications (BSC). A remote job entry station, or a different emulator, can connect to it.

The line accepts a call only while the program waits for one. Thus the line closes a connection immediately if the access method did not enable it.

These arguments are for all lines:

| Argument | Function |
| --- | --- |
| `lnctl=bsc` | The protocol: `bsc`, or `tele2` or `ibm1` for a typewriter terminal. |
| `dial=out` | How the line gets its connection. `in`: the other end calls. `out`: the program calls. `inout`: both can call. `no`: the line is leased, and always has the same other end. |
| `lport=33351` | The port for the calls of the other end. It is necessary, other than for `dial=out`. |
| `lhost=127.0.0.1` | The address of the host that the port uses. The default is all addresses. |
| `rhost=192.168.1.2` | The address of the other end of a leased line. |
| `rport=33351` | The port of the other end of a leased line. |
| `rto=3000` | The time in milliseconds that the program waits for data. The default for a typewriter terminal is 28000. 0 is no limit. |
| `pto=3000` | The time in milliseconds that the program waits for the answer of a station in a polling list. 0 is no limit. |

If the program calls, it dials the address and the port of the other end. The separator `D` is between the parts. For example, `127D0D0D1D37801` calls port 37801 of the same computer.

If the other end of a leased line does not answer, the next `ENABLE` command waits for a call from the other end.

These arguments are for typewriter terminals:

| Argument | Function |
| --- | --- |
| `term=tty` | The type of the terminal: `tty` is a teletype, `2741` is a typewriter 2741, and `rxvt4apl` is a typewriter 2741 with APL characters for the program `rxvt4apl`. |
| `code=ebcd` | The code of a typewriter 2741: `ebcd`, `corr` (correspondence code), or `none` (no conversion). |
| `uctrans=yes` | Change lowercase letters of the operator to uppercase letters. |
| `skip=88C9DF` | Do not send these characters of the program, in the code of the line. |
| `iskip=0A` | Ignore these characters of the operator, in ASCII. |
| `bs=dumb` | A backspace removes the last character. Use it if the Telnet program does not edit the line. |
| `break=dumb` | Ctrl-C interrupts the program. |
| `eol=0D` | The character at the end of a line. |
| `prepend=16` | Put a maximum of four characters before each line, in the code of the line. |
| `append=5B1F` | Put a maximum of four characters after each line, in the code of the line. |
| `crlf=yes` | Send a line feed after each carriage return. Only for `rxvt4apl`. |
| `sendcr=yes` | Send a carriage return after each line of the operator. |
| `binary=yes` | Ask the Telnet program for characters of eight bits. |
| `crlf2cr=yes` | Remove a line feed after a carriage return. |

The arguments `eto` and `ka` have no function.

## Groups of devices

Some adapters are a group of devices, and the arguments of all devices in the group must be the same. An OSA card works only after all its devices are attached. To change the arguments, detach all devices of the group, and then attach them again.

## Sockets

The address of a socket is a port, `host:port`, or the path of a Unix socket. If the address is only a port, all computers on the network can connect to it. Use `127.0.0.1:port` to permit only programs on the same computer.

A device has one client at a time. Other clients wait until the first one closes its connection. For a card reader, each connection is one deck of cards.

## Crates

| Crate | Contents |
| --- | --- |
| `hh-text` | The code pages, which convert characters between the guest and the host, and the symbols in a text. |
| `hh-devices` | The devices. They know files and cards, but not channels. |
| `hh-volume` | The data sets on the disks and the tapes of MVS, and the files of CMS on a tape: the functions that read them, and that make new disks and tapes. Only the commands `dataset` and `tape` use it. |
| `hh-controllers` | The control units. They do the channel commands with the devices. |
| `hh-host` | Files, sockets and programs of the host. |

The module `terminal` of `hh-devices` has these parts:

- `telnet` reads and writes the bytes of the Telnet protocol. It has no connection.
- `data_stream` finds positions in the data of a 3270 display.
- `logo` makes the first screen.
- `TerminalServer` accepts the clients. Each client has a thread that reads its data.
- `Terminal` keeps the input until the program reads it. The thread of the client waits while a channel program uses the terminal. Thus the program gets the input in the correct sequence.

The module `disk` of `hh-devices` has these parts:

- `model` contains the disk types, and the number of bytes that a record uses on a track.
- `TrackStore` reads and writes tracks. Each format of a disk image implements it.
- `track` finds the records in a track.
- `Disk` keeps the tracks that the program used last, and controls if the program can write.
- `create` makes a new disk image.
- `image` describes, examines and copies a complete disk image.
- `block` contains the disks with blocks. A group of blocks has the form of a track. Thus these disks use the same functions.
- `compressed` contains the format of compressed images. `layer` reads and writes one file, `space` finds free space in the file, and `method` has the compression methods. `queue` keeps the changed tracks until a thread compresses and writes them.
- `shared` controls which system has a disk. `DiskServer` gives a disk to other emulators, and `RemoteStore` takes the place of a disk image that a different emulator has.

The module `tape` of `hh-devices` has these parts:

- `TapeImage` reads and writes blocks and tape marks. Each format of a tape file implements it.
- `Tape` adds the functions that do not depend on the format, such as the block numbers and the end of the tape.
- `format` contains the headers of the AWS and FakeTape formats, and `blocks` uses them. `optical` reads the format of Optical Media Attach.

The module `network` of `hh-devices` has these parts:

- `HostNetwork` opens an adapter of the host. Its thread gets the data from the host.
- `Inbox` keeps the data until the program reads them. It is one buffer in the format for the program. Thus each packet needs only one copy.
- `block` contains the format of the blocks of CTCI and CTCT.
- `Pair` connects two emulators for CTCT.
- `ethernet` finds the computer for which a frame is, and calculates checksums.
- `Station` is the adapter LCS. `command` contains the commands of the program and the replies, and `table` reads the file with the connections. `node` is the mode SNA, and `llc` contains the headers of its frames.
- `OpenSystemsAdapter` is the adapter OSA. `protocol` contains the sequence of messages that starts the card, `message` contains their format, and `command` contains the commands for the network. `addresses` selects the packets for the program, and `packet` contains the headers of the packets.
- `Link` connects two emulators for CTCE. `LinkServer` contains the ports of a machine, because many links can use the same port.

The module `communication` of `hh-devices` has these parts:

- `unit` contains the format of the messages between the program and a controller 3705.
- `network` contains the state of the controllers and of the terminal. It has no connection to the host. Thus a test can send all messages of an access method.
- `line` contains a line of the adapter 2703. A `Line` has the connection to the host, and its operations are the functions of the adapter. A `Discipline` contains a protocol, without a connection: `bisync` is BSC, and `start_stop` is for typewriter terminals. `code` contains the codes of the typewriters.
- `FrontEnd` connects the network to a port. `TerminalServer::open_port` makes the port, and reads the protocol of the clients.

The module `compression` contains the compression methods for disks and tapes.

The module `disk` of `hh-controllers` does the channel commands. Each group of commands has its own file, such as `read` or `write`. `properties` contains the differences between the control units. `block_disk` contains the control unit of the disks with blocks.

The module `tape` of `hh-controllers` has the same structure. `model` contains the differences between the drives, `operation` and `subsystem` each contain a group of commands, and `sense` makes the sense data. `drive` contains the tape, the display and the automatic loader.

The module `network_card` of `hh-controllers` has the commands of OSA cards, and moves the packets between the data queues and the adapter.

The module `communication_controller` of `hh-controllers` has the commands of the controller 3705. Its `Pacer` asks the program to read the messages. The module `communication_adapter` has the commands of the adapter 2703.

The module `channel_adapter` of `hh-controllers` has the commands of the network adapters. `Link` is the side that is different for each type. LCS implements it. CTCI and CTCT implement `PacketLink`, which sends and receives packets, and `Packets` makes a `Link` from it. `Groups` finds the group for a new device. The module `enhanced` has the commands of CTCE. Its module `state` contains the state of the two sides and the effect of each command, without a network. Thus a test can examine all sequences of messages.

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
- If a typewriter gets two lines at the same time, the program reads one after the other. Hyperion ends the connection. HyperHyperion also ignores the characters after column 150, and does not end the connection.
- An empty line from a typewriter is a line with no characters. Hyperion asks the operator for a different line.
- A data chain that writes to a display is one record. Hyperion sends one record for each part.
- A client must tell the type of its terminal in 30 seconds.
- The addresses of the terminal server must have a port number, and the clients can also use version 6 of the Internet Protocol. A device with an address in the configuration accepts only clients with version 4.

### Disks

Random channel programs were compared with Hyperion: approximately 1,500,000 programs on 21 combinations of disks and control units. After each test, the disk images were identical. The status, the sense data and the data in storage were also identical, other than for these conditions:

- If a locate record domain ends too early because of an error, the sense data show the error. Hyperion replaces it with the error for an incomplete domain.
- If a record uses two tracks, a command that reads the count or the key puts the second part of the data directly after the first part. Hyperion leaves space between the parts, and ignores some bytes if the second part has a key.
- At the end of a cylinder, `READ MULTIPLE COUNT, KEY AND DATA` can report an error. Hyperion reports that the command is complete.
- A control unit forgets the parameters of a locate command at the end of the channel program. In Hyperion, they can have an effect on the multitrack commands of the next program, or cause a loop that does not end.
- A file mask must be correct, also if `PREFIX` tells the control unit not to examine the parameters.
- Commands that write can use data chaining. Hyperion rejects this.
- If the image has an incorrect number of heads for the disk type, the configuration is not correct.

The same programs were used with compressed images. Hyperion's tools `cckdcdsk` and `dasdcopy` also read the images and the shadow files that HyperHyperion wrote. These conditions are different:

- If a track has the length of an empty track, Hyperion does not write its data. HyperHyperion examines all bytes. Thus it keeps the data of record zero.
- HyperHyperion finds the free space from the tables each time that it opens a file to write. Thus an image is correct after a sudden end, and a repair is not necessary.
- A new version of a track does not replace the old one immediately. Hyperion moves tracks to make a file smaller while the system operates. HyperHyperion does not move tracks. It puts new data in the smallest sufficient free space. A file can thus be larger than with Hyperion.
- Two programs cannot use the same file at the same time if one of them can write to it.
- A damaged image is an error. Hyperion can replace a damaged track with an empty one.

Random channel programs were also compared for the disks with blocks: approximately 100,000 programs with all image formats. The disk images, the status, the sense data and the data in storage were identical, other than for these conditions:

- After `READ IPL`, a `READ` command without `LOCATE` reads nothing. In Hyperion, it continues with the blocks of an earlier channel program.
- The last block of an extent can have the highest number, hexadecimal `FFFFFFFF`. Hyperion rejects this.
- Hyperion accepts a disk image with tracks as a disk with blocks. HyperHyperion does not.

These tests were done with shared disks:

- MVS 3.8j used all its 28 disks from a server. It started, and it ran COBOL, FORTRAN, PL/I and sort jobs. The server was Hyperion, and then HyperHyperion with compression.
- Hyperion started the same system with 22 disks from a server of HyperHyperion, and it ran the same jobs. Its other 6 disks are 2314 disks, which had files.
- Three systems changed the same record 600 times at the same time, and no change was lost.

These conditions are different from Hyperion:

- A client can use disks with blocks. The client of Hyperion cannot open them.
- A client of HyperHyperion can use a disk whose control unit does not accept the command `SENSE ID`, such as a 2314. The client of Hyperion rejects such a disk from each server.
- For the address `localhost`, a client of Hyperion uses a special file of the host, and not the network. HyperHyperion does not have this file. Use `127.0.0.1` in the configuration of Hyperion.
- An unconditional reserve waits for a disk that a different system reserved. It does not end the reservation.
- The command `shrd` does not exist.

### Tapes

These tests were done:

- MVS 3.8j wrote three files with labels to a 3420 in two formats of records, unloaded the tape, and read the data again. Hyperion's tool `hetinit` made the tape, and its tool `hetmap` read the result.
- Linux on Z wrote and read 47 MB on a 3480, a 3490 and a 3590. The data were the same.

These conditions are different:

- A SCSI tape drive of the host cannot be used.
- The program cannot select a file of the host as the next tape. Thus the statement `AUTOMOUNT` has no effect, and the control unit rejects the command for this function.
- `DATA SECURITY ERASE` removes the data from the file.
- `SYNCHRONIZE` is also correct for a tape that the program can only read.
- The display shows only the messages of the program, and not the short messages of the drive, such as `REWINDNG`.

On a 3590, the command `mt eod` of Linux reports an error at the end of the data. The cause is the driver `tape_3590` of Linux, which does not see a tape mark when it moves the tape.

### Channel-to-channel adapters

Linux on Z used CTCI with its driver `ctcm`: it sent and received 20 MB, and the data were the same. Two Linux systems did the same test through CTCE: with HyperHyperion on the two sides, and with Hyperion on one side.

These conditions are different:

- CTCI gives only packets with version 4 of the Internet Protocol to the program. Hyperion also gives it packets with version 6, but marks them as version 4.
- CTCT accepts a connection from all ports of the other computer. Hyperion examines the port.
- If a CTCT connection ends, the side that waited accepts a new connection, and the devices need the operator until then.
- If the connection of a CTCE ends while a command waits, the command ends immediately with an error. In Hyperion, it waits for 1000 seconds.
- A CTCE command ends with the status "device end" after a command of the other side completed `PREPARE`. Hyperion gives only the status "channel end".
- `READ BACKWARD` of a CTCE gives the data to the program. Hyperion gives no data.
- If you detach one device of a group, the other ones stay. Hyperion removes all of them.

### LAN adapters

Linux on Z used LCS with its driver `lcs`: it sent and received 20 MB, and the data were the same.

These conditions are different:

- The adapter of the host operates from the start of HyperHyperion. In Hyperion, it operates only while the program uses the network. Frames from the host are lost until the program starts the network.
- If the adapter of the host is not in operation, the frames of the program are lost. In Hyperion, the command ends with an error.
- The primary connection also gets frames with other protocols, such as version 6 of the Internet Protocol. Hyperion discards them.
- HyperHyperion always selects the frames for groups of computers itself.
- A start of the adapter by the program removes old frames and replies.
- If a program sends a part of a packet without checksums, the adapter calculates only the checksum of the header.
- The table of connections cannot contain symbols, such as `$(CUU)`.
- You can use the option `-x` together with `-m` or `-o`.
- In the mode SNA, the adapter examines the sequence numbers of the frames. If a frame is lost, the adapter accepts no frame after it until the other computer sends the lost frame again. It discards repeated frames. Hyperion accepts all frames.
- In the mode SNA, the program gets the status "attention" again if it did not read all messages. Hyperion tries 20 times.

The tests of the mode SNA connect two adapters, and a test program does the work of VTAM. No test with VTAM was possible.

### Network cards

Linux on Z used OSA with its driver `qeth`, in layer 2 mode and in layer 3 mode. In each mode it sent and received 20 MB, and the data were the same.

These conditions are different:

- One input buffer can contain many packets. Hyperion puts one packet in each buffer.
- If the program has no free input buffer, the card keeps the packets until there is one. It loses packets only when its own buffer is full.
- The Ethernet address that the program gets is different from the address of the adapter of the host. In Hyperion, `hwaddr` is the address of the adapter of the host.
- For an address of the program that is not in the network of the host, the host gets a route. Hyperion changes the address of the other side of the adapter.
- The card sends a packet as a broadcast only if its address is a broadcast address.
- If the header of a packet is not for the selected layer, the program gets the buffer back with an error state.
- The adapter of the host opens when the program selects the layer. When the program stops the network, the adapter stays, but moves no data.

### Communications controllers

- If a client connects again immediately, the access method possibly did not complete the end of the last connection. Hyperion then calls too early, and the access method ends the new connection. HyperHyperion waits for the access method, for a maximum of 3 seconds.
- A client can connect before the program starts the controllers. The controller calls when the program permits calls. In Hyperion, the client must connect again.
- After an error of the connection, the access method gets a message. Hyperion sends it only if the client closes the connection.
- A Telnet client can negotiate the options of the protocol in all sequences. Hyperion accepts only one sequence.
- A client with the type 3287 is a 3270 printer. In Hyperion it is a typewriter.
- A long line from a typewriter becomes a chain of messages. Hyperion ignores the characters that do not agree with the size of a block.
- Hyperion uses each value of `emu3791` that is not `1` as `yes`. HyperHyperion accepts only `yes`, `no`, `1` and `0`.
- The controller ignores input of a terminal that the program did not start.

### Communication lines

These tests were done with MVS 3.8j:

- A teletype used TSO through TCAM: logon, commands, an interruption and logoff.
- A remote job entry station sent a job to JES2 through a BSC line, and got the printed result.
- A typewriter 2741 connected to TSO through TCAM with the two codes. TCAM needs each carriage return two times. This is a known problem of this MVS system with Hyperion too.

These conditions are different from Hyperion:

- If the operator sends two lines at the same time, each command of the program gets one line. Hyperion gives all of them to one command.
- If a line fills the storage of a command exactly, the next command gets the next line. In Hyperion it gets an empty line, and TCAM then ends the connection.
- An interruption of the operator has an immediate effect. In Hyperion it has an effect after the program reads.
- If the program polls stations, the line also sends the character `ENQ`, which a station needs for its answer. If no station has data, the command is complete. In Hyperion this is an error in the list.
- If a polled station does not answer, the command has a time-out error.
- After a transparent block, the line can receive the end of the transmission. Hyperion handles it as text.
- The program can make calls. In Hyperion, the command `DIAL` always fails.
- If the program halts a wait, it always gets the status unit exception. Hyperion can lose the halt function when the command starts at the same time.
- An argument with an incorrect value is an error. Hyperion ignores some of them.
- The port must be free when the line starts. Hyperion tries again each 5 seconds.
