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

These functions use the data sets of an MVS disk, and do not start a machine. Only two of them write to a disk: `load` makes a new file, and `correct-svclib` changes one data set.

| Command | Function |
| --- | --- |
| `hyperhyperion dataset list FILE [PATTERN]` | Lists the data sets. In `PATTERN`, the character `*` is for any characters. |
| `hyperhyperion dataset members FILE NAME` | Lists the members of a partitioned data set. |
| `hyperhyperion dataset read FILE NAME` | Writes a data set to the output. `NAME` can include a member. |
| `hyperhyperion dataset extract FILE NAME DIRECTORY` | Writes each member to a file. |
| `hyperhyperion dataset load LAYOUT FILE` | Makes a new disk with data sets from files. See [Make a disk with data sets](#make-a-disk-with-data-sets). |
| `hyperhyperion dataset correct-svclib FILE` | Corrects the addresses in `SYS1.SVCLIB` of OS/360. |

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
- No command replaces a file that exists. Only `correct-svclib` changes an existing disk. With `--shadow`, it writes the changes to the shadow file.
- Some programs give members names that are not text. Such a name shows `%` and two hexadecimal digits for each of these bytes. In a file name, `=` and two hexadecimal digits are for a character that is not safe there.
- Stop the emulator before you read a disk that it uses.
- The commands cannot read VSAM data sets, data sets with an index, or the data sets of disks with blocks.

These functions replace the Hyperion programs `dasdls`, `dasdcat`, `dasdpdsu`, `dasdseq`, `dasdload` and `dasdisup`.

### Make a disk with data sets

`dataset load` reads a description of the disk. The description has the same format as for the Hyperion program `dasdload`. The first line is for the disk, and each of the other lines is for a data set:

```text
# Name  Type    Cylinders  Program
MVSRES  3350    *          ieaipl00.rdr

# Data set    Method and file       Space         Organization and records
SYS1.LINKLIB  XMIT linklib.xmi      CYL 30 5
SYS1.PARMLIB  VS   parmlib.vs       CYL 2
SYS1.DATA     SEQ  data.bin         TRK 5 1 0     PS FB 80 3120
SYS1.PROCLIB  EMPTY                 TRK 10 5 20   PO FB 80 3120
SYS1.LOGREC   DIP                   CYL 1 0 0     PS U 0 1944
SYSVTOC       VTOC                  CYL 1
```

- The line of the disk has the volume name, the disk type, the number of cylinders, and the program that the machine loads at an IPL. An `*` is for the usual number of cylinders. The program is an object deck.
- The line of a data set has the name, the method, the file, the unit (`TRK` or `CYL`), the primary space, the secondary space, and the number of directory blocks. Then it has the organization, the record format, and the lengths of a record, a block and a key. You can omit the values at the end.
- A line that is empty, or that starts with `#` or `*`, has no effect.

| Method | Contents of the data set |
| --- | --- |
| `XMIT FILE` | The members from a file of the TSO command `TRANSMIT`. |
| `VS FILE` | The members from a file of the program `IEBCOPY`, without block and record lengths. |
| `SEQ FILE` | The records from a file. All have the same length. |
| `EMPTY` | No data. A partitioned data set gets an empty directory. |
| `DIP` | The start of the error log of the system. |
| `CVOL` | A catalog of OS/360 with the entries that the system needs to start. |
| `VTOC` | The place for the table of contents. Without this line, it comes after the last data set. |

For `XMIT` and `VS`, the organization and the lengths come from the file. These data sets get more space than the description tells, if the members need it.

| Option | Function |
| --- | --- |
| `-a`, `--alternate` | Adds the alternate cylinders of the disk type. |
| `-c`, `--compress METHOD` | Makes a compressed disk: `none`, `zlib` or `bzip2`. |
| `-l`, `--large` | The new disk can be one file that is larger than 2 GB, or larger than 4 GB if it is compressed. |

In OS/360, the programs in `SYS1.SVCLIB` contain the addresses of other programs in this library. `dataset load` gives the programs new addresses. Thus, do `dataset correct-svclib` before the first IPL. The program `IEHIOSUP` of OS/360 has the same function.

`dataset load` has two differences from Hyperion:

- If the data sets do not fit on the disk, the command stops with an error and removes the file. Hyperion adds cylinders.
- On a 2311 disk, the program for the IPL is always on the second track.

## Tape files

These functions make, read and copy tape files, and do not start a machine. They never change an existing tape.

| Command | Function |
| --- | --- |
| `hyperhyperion tape create FILE [NAME [OWNER]]` | Makes an empty tape. Without a name, the tape has no labels. |
| `hyperhyperion tape list FILE` | Lists the data sets of a tape with labels. |
| `hyperhyperion tape map FILE` | Shows each file between two tape marks, with its blocks and its labels. |
| `hyperhyperion tape read FILE [NUMBER]` | Writes a data set to the output. `NUMBER` is its position on the tape, from 1. |
| `hyperhyperion tape copy FILE NEW` | Makes a copy, which can have a different format. |
| `hyperhyperion tape split FILE NEW COUNT [NEW COUNT] ... [NEW]` | Copies the files of a tape to more than one new tape. |
| `hyperhyperion tape build FILE SOURCE ...` | Makes a tape with data sets from files of the host. |
| `hyperhyperion tape cms list FILE` | Lists the files of CMS on a tape. |
| `hyperhyperion tape cms load CONTROL FILE` | Writes files of CMS to new files of the host. |
| `hyperhyperion tape cms dump CONTROL FILE` | Makes a tape for CMS from files of the host. |

For example, these commands make a compressed tape from an AWS tape, and then show the second data set as text:

```sh
hyperhyperion tape copy backup.aws backup.het
hyperhyperion tape read backup.het 2 --text
```

The extension of a new file selects its format: `aws`, `het` (compressed) or `fkt`. The start of an existing file shows its format.

| Option | Function |
| --- | --- |
| `-c`, `--compress METHOD` | A new tape uses this compression method: `none`, `zlib` or `bzip2`. |
| `--level NUMBER` | The level of the compression, from 1 to 9. |
| `--chunk-size BYTES` | The largest part of a block in a new tape, from 4096 to 65535. |
| `-t`, `--text` | `read` converts the data to lines of text. |
| `-c`, `--cards` | `read` does the same, without the sequence numbers in columns 73 to 80. |
| `-b`, `--blocks` | `read` writes the blocks as they are on the tape. |
| `-f`, `--format RECFM` | `read` uses this record format, and not that of the label. |
| `-r`, `--record-length BYTES` | `read` uses this record length, and not that of the label. |
| `-n`, `--no-labels` | `read` does not examine the labels. `NUMBER` is then the position of a file between two tape marks. |
| `-o`, `--output FILE` | `read` writes to a new file. |
| `--code-page NAME` | The code page for the labels and the text. |

- No command replaces a file that exists. After an error, the new file does not stay.
- `split` counts the files between tape marks. A data set with labels has three of them.
- `map` does not show the empty files at the end of a tape.

### Data sets from files

The command `tape build` makes a tape from text files or binary files. This example makes a tape with two data sets, `MY.JOBS.F0001` and `MY.JOBS.F0002`:

```sh
hyperhyperion tape build jobs.het one.jcl two.jcl --volume TAPE01 --dataset MY.JOBS --separate
```

| Option | Function |
| --- | --- |
| `-v`, `--volume NAME` | The name of the tape. Without it, the tape has no labels. |
| `-d`, `--dataset NAME` | The name of the data set, with 17 characters or less. |
| `-s`, `--separate` | Each file becomes a data set, and its number is a part of the name. Without this option, one data set contains all files. |
| `-r`, `--record-length BYTES` | The length of a record. The default is 80. |
| `-b`, `--blocking NUMBER` | The number of records in a block. The default is 1. |
| `--binary` | The files are not text, and their data do not change. |
| `--ascii-labels` | The labels have the character set ASCII. |

- Each line becomes a record. Blanks fill a short line, and a long line loses its end.
- A source with the name `@list` is a file with one name in each line. The word `BIN` before a name is for a binary file.
- The last block of a binary file can be short.

### Files of CMS

The program `VMFPLC2` and the command `TAPE` of CMS exchange files on a tape. `tape cms list` and `tape cms load` read the two formats. `tape cms dump` writes the format of `VMFPLC2`. With the option `-t`, it writes the format of `TAPE`, which early versions of CMS such as VM/370 can read.

A control file connects the files of CMS to files of the host. Each line describes one file:

```text
* Name   Type     Mode Format Length Contents  File of the host
  MYTEST ASSEMBLE A1   F      80     TEXT      mytest.asm
  MYTEST DATA     A1   V             BINARY    mytest.dat
  @TM
```

| Part | Function |
| --- | --- |
| Name, type | 1 to 8 letters, digits, or the characters `$ # @ + - : _`. |
| Mode | The letter of the disk, and a digit from 0 to 6. The digit is optional. |
| Format | `F` for records of the same length, or `V` for records of different lengths. Only `F` has a length. |
| Contents | `TEXT` is for lines of text, and `BINARY` for data without records. `STRUCTURED` is for records that each start with their length in two bytes. |
| `@TM` | `dump` writes a tape mark. |

- The line can start with a code page, such as `819/1047`.
- A line that starts with `*`, `;` or `#` is a comment. A name with blanks must have quotation marks.
- `load` compares the name, the type and the format. An entry without a file on the tape is an error, and the other files stay.
- CMS has no empty files. Thus `dump` writes one blank for an empty file.

### Differences from Hyperion

These functions replace the Hyperion programs `hetinit`, `hetget`, `hetmap`, `hetupd`, `maketape`, `tapecopy`, `tapemap`, `tapesplt` and `vmfplc2`.

- `tape read` reads records that continue in the next block, which `hetget` does not.
- `tape build` writes the correct day and century in the labels. `maketape` writes the day before, and the years from 1900. If one block has data of a text file and of a binary file, `maketape` does not convert the text correctly.
- `tape cms load` removes all blanks at the end of each line of text. `vmfplc2` keeps some of them if the record continues in the next block.
- `tape cms dump` refuses a file with more than 65535 records for the format of `TAPE`. `vmfplc2` writes an incorrect number of records.
- The tape commands cannot use a real SCSI tape drive, which `tapecopy` can.

## For developers

The crate `hh-cli` contains the program. It uses only the functions of `hh-system`, and it has no functions of the machine. The functions for disk images use `hh-devices`. The functions for data sets and for tapes use `hh-volume`.

All news goes through one queue to one thread: the keys, the responses to commands, and the events of the machine. Only this thread writes on the screen. A second thread does the commands. Thus the CPUs never wait for the terminal, and the messages continue during a long command.
