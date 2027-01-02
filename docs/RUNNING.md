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

## For developers

The crate `hh-cli` contains the program. It uses only the functions of `hh-system`, and it has no functions of the machine.

All news goes through one queue to one thread: the keys, the responses to commands, and the events of the machine. Only this thread writes on the screen. A second thread does the commands. Thus the CPUs never wait for the terminal, and the messages continue during a long command.
