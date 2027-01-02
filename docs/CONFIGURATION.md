# Configuration

This document tells you how to describe a machine in a configuration file. [Devices](DEVICES.md) tells you which device types you can use, and their arguments.

## Formats

HyperHyperion can read four formats. The end of the file name selects the format.

| File name | Format |
| --- | --- |
| `.toml` | TOML |
| `.yaml`, `.yml` | YAML |
| `.json` | JSON |
| All other names | The configuration file of Hyperion |

You can continue to use the files that you have for Hyperion. For a new file, we recommend TOML, because you can write comments in it and it is easy to change.

To change a file to a different format, use this command:

```sh
hyperhyperion config convert hercules.cnf machine.toml
```

### Hyperion

```
CPUSERIAL 002623
CPUMODEL  3090
ARCHLVL   z/Arch
NUMCPU    2
MAINSIZE  4G
LOADPARM  0120....
CNSLPORT  3270
MSGLEVEL  VERBOSE

000C    3505  cards/job.txt ascii
000E    1403  print00e.txt crlf
0120    3390  dasd/linux.cckd
0200.4  3270
```

### TOML

```toml
commands = ["msglevel verbose"]

[machine]
architecture = "z/Arch"
cpus = 2
main_storage = "4G"
serial = "002623"
model = "3090"
load_parameter = "0120...."

[console]
port = 3270

[[device]]
number = "000C"
type = "3505"
args = ["cards/job.txt", "ascii"]

[[device]]
number = "000E"
type = "1403"
args = ["print00e.txt", "crlf"]

[[device]]
number = "0120"
type = "3390"
args = ["dasd/linux.cckd"]

[[device]]
number = "0200"
count = 4
type = "3270"
```

### YAML

```yaml
commands: [msglevel verbose]
machine:
  architecture: z/Arch
  cpus: 2
  main_storage: 4G
  serial: "002623"
  model: "3090"
  load_parameter: "0120...."
console:
  port: 3270
device:
  - { number: "000C", type: "3505", args: [cards/job.txt, ascii] }
  - { number: "000E", type: "1403", args: [print00e.txt, crlf] }
  - { number: "0120", type: "3390", args: [dasd/linux.cckd] }
  - { number: "0200", count: 4, type: "3270" }
```

### JSON

```json
{
  "commands": ["msglevel verbose"],
  "machine": {
    "architecture": "z/Arch",
    "cpus": 2,
    "main_storage": "4G",
    "serial": "002623",
    "model": "3090",
    "load_parameter": "0120...."
  },
  "console": { "port": 3270 },
  "device": [
    { "number": "000C", "type": "3505", "args": ["cards/job.txt", "ascii"] },
    { "number": "000E", "type": "1403", "args": ["print00e.txt", "crlf"] },
    { "number": "0120", "type": "3390", "args": ["dasd/linux.cckd"] },
    { "number": "0200", "count": 4, "type": "3270" }
  ]
}
```

## Help from your editor

The file [config.schema.json](config.schema.json) is a JSON Schema. It describes the TOML, YAML and JSON formats. With it, many editors show the properties while you type, and mark the errors. Put its address in the configuration file:

| Format | Position | Text |
| --- | --- | --- |
| TOML | First line | `#:schema ADDRESS` |
| YAML | First line | `# yaml-language-server: $schema=ADDRESS` |
| JSON | First property | `"$schema": "ADDRESS"` |

`ADDRESS` can be the name of a file, or this address:

```
https://raw.githubusercontent.com/HyperHyperion/core/main/docs/config.schema.json
```

That address gives the schema of the newest version. To get the schema of the version that you use, write it to a file:

```sh
hyperhyperion config schema > config.schema.json
```

The schema does not know the device types and their arguments. Use `hyperhyperion config check machine.toml` to examine a file without an editor.

## Properties

All properties are optional. If the type is "text", put the value in quotation marks.

### `machine`

| Property | Hyperion statement | Type | Function |
| --- | --- | --- | --- |
| `architecture` | `ARCHLVL`, `ARCHMODE` | text | `S/370`, `ESA/390` or `z/Arch` |
| `cpus` | `NUMCPU` | number | The number of CPUs at the start |
| `max_cpus` | `MAXCPU` | number | The largest number of CPUs |
| `main_storage` | `MAINSIZE` | text | The size of main storage, such as `16M` or `4G` |
| `expanded_storage` | `XPNDSIZE` | text | The size of expanded storage |
| `serial` | `CPUSERIAL` | text | The serial number: up to 6 hexadecimal digits |
| `model` | `CPUMODEL` | text | The type of the CPU, such as `3090` |
| `version` | `CPUVERID` | text | The version code: 2 hexadecimal digits |
| `always_has_version` | `CPUVERID` with `FORCE` | true or false | A z/Architecture CPU also shows the version code |
| `manufacturer` | `MANUFACTURER` | text | The name of the manufacturer |
| `model_name` | `MODEL` | text | The name of the model |
| `plant` | `PLANT` | text | The plant that made the machine |
| `partition` | `LPARNUM` | text | The number of the logical partition, or `BASIC` |
| `partition_name` | `LPARNAME` | text | The name of the logical partition |
| `load_parameter` | `LOADPARM` | text | The parameter for the program that starts first |
| `code_page` | `CODEPAGE` | text | The character sets of the host and of the guest, such as `819/1047` |
| `legacy_sense_id` | `LEGACYSENSEID` | true or false | The old card readers and printers accept the command `SENSE ID` |

The letter after the size of a storage can be `B`, `K`, `M`, `G`, `T`, `P` or `E`. Without a letter, the size is in megabytes.

### `clock`

| Property | Hyperion statement | Type | Function |
| --- | --- | --- | --- |
| `epoch` | `SYSEPOCH` | number | The year in which the clock starts from zero: 1900 or 1960 |
| `year_offset` | `YROFFSET` | number | The number of years to add to the year of the host |
| `time_zone` | `TZOFFSET` | text | The difference from UTC in hours and minutes, such as `+0200` |

### `console`

| Property | Hyperion statement | Type | Function |
| --- | --- | --- | --- |
| `port` | `CNSLPORT` | number | The TCP port for the clients of the consoles and the terminals |
| `address` | `CNSLPORT` with `address:` | text | The address of the host. Without it, the server accepts clients at all addresses |
| `logo` | `HERCLOGO` | text | The file with the first screen of a terminal |

### `sharing`

| Property | Hyperion statement | Type | Function |
| --- | --- | --- | --- |
| `port` | `SHRDPORT` | number | The TCP port at which other emulators can use the disks of this machine. Without it, or with `0`, they cannot |
| `address` | `SHRDPORT` with `address:` | text | The address of the host. Without it, the server accepts clients at all addresses |

The clients do not need a password. Read [Devices](DEVICES.md#disks-that-more-than-one-emulator-uses) before you use this.

### `device`

| Property | Type | Function |
| --- | --- | --- |
| `number` | text | The device number: 4 hexadecimal digits |
| `count` | number | The number of devices. Their numbers follow the first one |
| `type` | text | The device type |
| `args` | list of text | The arguments of the device type, in the same sequence as in Hyperion |

A device number must be in quotation marks. Without them, YAML reads `0200` or `00E0` as a different number. HyperHyperion reports this as an error.

The number can also have each form that Hyperion permits: `0200-020F` is a range, `0200.16` has a decimal count, `0200,0280` is a list, and `1:0200` is on channel set 1.

### `commands` and `start_commands`

These are lists of operator commands. The system does `commands` before it attaches the devices, and `start_commands` after this. For example, you can start the operating system with `start_commands`.

In a Hyperion file, a statement that is not in the tables above is also an operator command. The system attaches the devices and does the commands in the sequence of the file.

## Symbols

The arguments of devices and the commands can contain symbols, such as `$(HOME)` or `${PORT=3270}`. In a Hyperion file, all statements can contain them. The text after `=` is the value if the symbol does not have one.

A symbol gets its value from the statement `DEFSYM` in a Hyperion file, or from the environment of the host. HyperHyperion also defines `VERSION`, `HOSTOS`, `HOSTARCH`, `HOSTNAME`, `DATE` and `TIME`.

The arguments of a device can also contain `$(CUU)`, `$(CCUU)`, `$(DEVN)` and `$(CSS)`. These are the device number with 3 or 4 digits, and the channel set. Use them if one entry describes more than one device.

## Errors

If a Hyperion file has errors, HyperHyperion reports all of them, with the number of each line. For the other formats, it reports the first error and its position. A property with an unknown name is an error.

## Differences from Hyperion

- The properties have their values before the system attaches the first device. In Hyperion, a statement has no effect on the devices before it.
- In a Hyperion file, `MODEL` can have more than one name. HyperHyperion uses only the first one.
- A file cannot be a REXX program.
- If a word has a quotation mark in the middle, such as `sf="a b"`, the marks do not become a part of the argument.

## For developers

The crate `hh-system` contains the configuration. `MachineConfig::load` reads a file, and `MachineConfig::to_text` writes one. The result is the same for all formats. Thus one program can change a file from one format to a different one.

To add a property:

1. Add a field to `MachineProperties`, `ClockProperties` or `ConsoleProperties`.
2. Add the Hyperion statement to `MachineConfig::set` and to `write` in the module `hyperion`.
3. If the value has a special form, add its type to the module `value`.
4. If the value is text with a special form, write `#[schemars(with = "Text<...>")]` before the field, and implement `TextForm` in the module `schema`.
5. Add the property to this document, and to the test `all_properties_stay_in_each_format`.
6. Write the schema again with `cargo run -p hh-cli -- config schema > docs/config.schema.json`. A test fails if you do not do this.
