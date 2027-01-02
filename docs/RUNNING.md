# Running a machine

This document tells you how to start the program and how to use its window.

## Start the program

1. Make a [configuration file](CONFIGURATION.md), or use one that you have for Hyperion.
2. Start the program with the name of the file:

   ```sh
   hyperhyperion -f machine.toml
   ```

3. Load the operating system from its device:

   ```
   ipl 0150
   ```

4. Before you close the window, stop the operating system. Then end the program:

   ```
   quit
   ```

## The window

Type a command on the last line and press Enter. The messages are above this line.

| Color | Meaning |
| --- | --- |
| Usual color | Messages of the program, and the responses to your commands |
| Green | The output of a console in the machine |
| Red | Errors, and CPUs that cannot continue |

[Operator commands](OPERATOR.md) tells you all commands, and how to answer on a console.

| Key | Function |
| --- | --- |
| Up, Down | Shows the lines that you typed before. |
| Left, Right, Home, End | Moves the cursor. |
| Esc | Removes the line. |
| Ctrl+U, Ctrl+K | Removes the text before or after the cursor. |
| Ctrl+C | Shows how to end the program. It does not end the program, so that you do not stop the machine accidentally. |

## Options

| Option | Function |
| --- | --- |
| `-f`, `--config FILE` | The configuration file. Without this option, the program uses the first of these files in the current directory: `hyperhyperion.toml`, `hyperhyperion.yaml`, `hyperhyperion.json`, `hercules.cnf`. |
| `-r`, `--script FILE` | A file with commands that the program does after the start. Without this option, the program uses `hercules.rc` in the current directory, if it exists. |
| `-s`, `--symbol NAME=VALUE` | Defines a [symbol](CONFIGURATION.md#symbols). You can use this option more than one time. |
| `-p`, `--plain` | Reads and writes lines of text, without colors and without control of the terminal. |
| `-c`, `--control ADDRESS` | Opens the [control interface](CONTROL.md), so that a different program can control the emulator. |
| `-h`, `--help` | Shows all options. |
| `-V`, `--version` | Shows the version. |

The environment variables `HERCULES_CNF` and `HERCULES_RC` can also give the names of the two files.

## Run without a window

If the input or the output is not a terminal, the program reads and writes lines of text. At the end of the input, the machine continues to run.

To end the program, send it a signal such as `SIGTERM`. The devices then write their last data to the files. The program does not stop the operating system in the machine before this.

If the program has a window and its terminal goes away, the program ends in the same way.

## Configuration files

| Command | Function |
| --- | --- |
| `hyperhyperion config check FILE` | Examines a file, and shows all errors. |
| `hyperhyperion config convert OLD NEW` | Writes a configuration in a different format. The name of the new file selects the format. |
| `hyperhyperion config schema` | Shows the JSON Schema of the formats TOML, YAML and JSON. |

`convert` does not replace a file that exists. It tells you which parts of the old file are not in the new file, such as comments.

## Disk images

These functions do not start a machine:

| Command | Function |
| --- | --- |
| `hyperhyperion disk create FILE TYPE [VOLUME]` | Makes an empty disk, such as `3390-3` or `3370`. |
| `hyperhyperion disk info FILE` | Shows the type, the size, the name of the volume and the format. |
| `hyperhyperion disk check FILE` | Reads the complete disk, and shows all errors. It does not repair the disk. |
| `hyperhyperion disk copy OLD NEW` | Makes a copy, which can have a different format. |

For example, these commands make a compressed disk, and then a copy that is not compressed:

```sh
hyperhyperion disk create work01.cckd 3390-3 WORK01 --compress zlib
hyperhyperion disk copy work01.cckd work01.ckd
```

| Option | Function |
| --- | --- |
| `-c`, `--compress METHOD` | The new image is compressed. The method is `zlib`, `bzip2` or `none`. |
| `-l`, `--large` | The new image can be larger than 2 GB, or larger than 4 GB if it is compressed. |
| `-s`, `--size NUMBER` | The number of cylinders or blocks of a new disk. |
| `-a`, `--alternate` | Adds the alternate cylinders to a new disk. |
| `--shadow FILE` | `info`, `check` and `copy` also use the changes in the shadow files. |

- No command replaces a file that exists. If a command has an error, it removes its new file.
- Without `VOLUME`, a new disk has no label.
- Without `--large`, a disk of more than 2 GB that is not compressed gets more than one file.
- A copy has the same serial number as the old disk.
- Stop the emulator before you copy a disk that it uses.

These functions replace the Hyperion programs `dasdinit`, `dasdcopy`, `cckdcomp`, `cckdcdsk` without a repair, and `convto64`.

## Data sets on a disk

These functions read the data sets of an MVS disk, and do not start a machine. They never change the disk.

| Command | Function |
| --- | --- |
| `hyperhyperion dataset list FILE [PATTERN]` | Lists the data sets. In `PATTERN`, the character `*` is for any characters. |
| `hyperhyperion dataset members FILE NAME` | Lists the members of a partitioned data set. |
| `hyperhyperion dataset read FILE NAME` | Writes a data set to the output. `NAME` can include a member. |
| `hyperhyperion dataset extract FILE NAME DIRECTORY` | Writes each member to a file. |

For example, these commands show a member, and then write all members of a library to files:

```sh
hyperhyperion dataset read mvsres.cckd 'SYS1.MACLIB(ACB)' --cards
hyperhyperion dataset extract mvsres.cckd SYS1.MACLIB maclib --cards --suffix .mac
```

| Option | Function |
| --- | --- |
| `-t`, `--text` | Converts the data to lines of text. |
| `-c`, `--cards` | The same, without the sequence numbers in columns 73 to 80. |
| `-o`, `--output FILE` | `read` writes to a new file. |
| `--suffix TEXT` | `extract` adds this text to each file name. |
| `--code-page NAME` | The code page for the names and the text. |
| `--shadow FILE` | Also uses the changes in the shadow files. |

- Without `--text` or `--cards`, the data stay as they are. A record of variable length then has its four bytes with the length before it.
- No command replaces a file that exists.
- Some programs give members names that are not text. Such a name shows `%` and two hexadecimal digits for each of these bytes. In a file name, `=` and two hexadecimal digits are for a character that is not safe there.
- Stop the emulator before you read a disk that it uses.
- The commands cannot read VSAM data sets, data sets with an index, or the data sets of disks with blocks.

These functions replace the Hyperion programs `dasdls`, `dasdcat`, `dasdpdsu` and `dasdseq`.

## For developers

The crate `hh-cli` contains the program. It uses only the functions of `hh-system`, and it has no functions of the machine. The functions for disk images use `hh-devices`. The functions for data sets use `hh-volume`.

All news goes through one queue to one thread: the keys, the responses to commands, and the events of the machine. Only this thread writes on the screen. A second thread does the commands. Thus the CPUs never wait for the terminal, and the messages continue during a long command.
