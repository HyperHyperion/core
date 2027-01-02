# Operator commands

This document tells you how to control a running machine. The names of the commands agree with those of Hyperion.

Uppercase and lowercase letters are the same in the name of a command. `[ ]` shows a part that you can leave out. `|` shows a choice. A device is a hexadecimal device number, such as `0190`.

## Start and stop

| Command | Function |
| --- | --- |
| `ipl device \| file [CLEAR] [LOADPARM text] [INITRD file] [PARM text]` | Loads a program from a device or a file and starts it. |
| `iplc device \| file [LOADPARM text] [INITRD file] [PARM text]` | Clears the machine, loads a program from a device or a file and starts it. |
| `start [device]` | Starts the selected CPU, or a printer or a punch that is stopped. |
| `stop [device]` | Stops the selected CPU, or a printer or a punch. |
| `startall` | Starts all CPUs. |
| `stopall` | Stops all CPUs. |
| `restart` | Causes a restart interruption in the selected CPU. |
| `ext` | Presses the interrupt key. One CPU gets an external interruption. |
| `store` | Stores the status of the selected CPU in main storage. The CPU must be stopped. |
| `sysreset [CLEAR \| NORMAL]` | Resets all CPUs and devices. |
| `sysclear` | Resets all CPUs and devices, and clears the registers and main storage. |
| `cpu [address [command]]` | Selects the CPU for the next commands, or for one command. |
| `qproc` or `qcpu` | Shows the state of each CPU. |
| `ssd [seconds]` | Requests that the operating system shuts down. |
| `quit` or `exit` | Ends the system. The devices write their last data to the files. |

### Start a program from a file

If the first argument of `ipl` is not a device number, it is the name of a file:

| File | Result |
| --- | --- |
| A Linux kernel | `INITRD` gives the file with the initial RAM disk. `PARM` gives the command line. |
| A list with the extension `.ins` | Each line contains the name of a file and its address, such as `initrd.img 0x1000000`. The files are in the directory of the list. A line that starts with `*` or `#` is a comment. |
| A different file | The file goes to the address zero. |

For example, this command starts a Linux kernel:

```
ipl vmlinuz initrd initrd.gz parm root=/dev/dasda1
```

`PARM` uses all of the text that follows it. Thus it must be the last option.

### Linux from a disk

To start Linux from a disk, use the number of the disk, such as `ipl 200`. The boot loader `zipl` must be on the disk. The Linux commands `dasdfmt`, `fdasd` and `zipl` prepare an emulated disk as they prepare a real one. `LOADPARM` selects an entry in the menu of the boot loader.

If you use the command `reboot` in Linux, the machine starts from the same disk again. If Linux came from a kernel file, it cannot do this. Then use `ipl` again.

## Devices

| Command | Function |
| --- | --- |
| `attach device type [arguments]` | Adds one or more devices. |
| `detach device` | Removes one or more devices. |
| `devinit device [arguments]` | Puts a different file into a device, or opens the same file again. |
| `devlist [device \| class]` | Shows the devices. |
| `devinit device *` | Removes the tape from a drive. |
| `i device` | Gives the status "attention" of a device to the program. |

[Devices](DEVICES.md) tells you the types and their arguments. If a command cannot open a new file, the device keeps the old one.

To put a tape into a drive, use `devinit` with the name of the tape file, for example `devinit 480 tapes/backup.het`. The program then gets a signal that the drive is ready. If a cartridge drive shows a message, the window shows it too, for example `device 0:0480: the display shows "MBACKUP "`.

An ESA/390 or z/Architecture operating system receives a message from the machine when you add or remove a device. For example, Linux finds a new disk automatically.

To type on a console in the window, start the line with the command prefix of the console. The first console has the prefix `/`, unless its configuration gives a different one. For example, `/r 0,clpa` sends `r 0,clpa`. Each console has a different prefix.

### The console of the service processor

An operating system can use the service processor as a console. For example, Linux writes its messages on it. This console needs no device.

| Line | Function |
| --- | --- |
| `.text` | Sends a command to the operating system. |
| `!text` | Sends an urgent command. |

If a console device has the prefix `.` or `!`, the line goes to that device.

`ssd` requests that the operating system shuts down. Linux accepts this request. If a system does not accept it, the command tells you this.

## Registers and storage

| Command | Function |
| --- | --- |
| `psw` | Shows the PSW of the selected CPU. |
| `gpr [register=value]` | Shows the general registers, or changes one of them. |
| `cr [register=value]` | Shows the control registers, or changes one of them. |
| `ar` | Shows the access registers. |
| `fpr` | Shows the floating-point registers. |
| `pr` | Shows the prefix register. |
| `r address[.length \| -address \| =digits]` | Shows or changes main storage at a real address. |
| `abs address[.length \| -address \| =digits]` | Shows or changes main storage at an absolute address. |
| `ipending` | Shows the interruptions that wait for a CPU. |

The number of a register is decimal. All other numbers are hexadecimal. For example, `r 200.10` shows 16 bytes, and `r 200=47F00200` changes 4 bytes.

## Properties

You can type the name of a property of the [configuration](CONFIGURATION.md) as a command:

- `mainsize` shows the value.
- `mainsize 32M` changes the value. For most properties, all CPUs must be stopped.

Hyperion has some statements that have no effect in HyperHyperion, such as `panrate`. The system accepts them, and tells you that they have no effect.

## Other commands

| Command | Function |
| --- | --- |
| `help [command]` | Shows the commands. |
| `message text`, `msg` or `msgnoh` | Shows a text to the operator. |
| `defsym [name [value]]` | Defines a symbol, or shows all symbols. |
| `delsym name` | Removes a symbol. |
| `hao TGT expression \| CMD command \| LIST \| DEL number \| CLEAR` | Changes the rules of the automatic operator. |
| `script file` | Does the commands in a file. |
| `pause seconds` | Waits before the next command of a script. |
| `diag8cmd [ENABLE \| DISABLE]` | Lets programs do operator commands with the instruction DIAGNOSE. |
| `version` | Shows the version of the program. |
| `uptime` | Shows the time since the start of the system. |

A line that starts with `#` or `*` is a comment. If a command in a script is not successful, the script continues with the next line. The script shows the comments that start with `*`.

**Warning:** after `diag8cmd enable`, a program in the machine can do all commands. Thus it can read and change files of the host through devices. Use this only with programs that you trust.

## The automatic operator

The automatic operator does a command when it finds a message. For example, this rule answers the first question of MVS:

```
hao tgt IEA101A
hao cmd /r 0,clpa
```

`hao tgt` gives the target, which is a regular expression. `hao cmd` gives the command for the last target. `hao list` shows the rules and their numbers.

The command can contain parts of the message:

| Text | Value |
| --- | --- |
| `$1` to `$99` | The group of the target with this number |
| ``$` `` | The part of the message before the target |
| `$'` | The part of the message after the target |
| `$$` | One dollar sign |

The rules apply to all messages of the system and of its consoles, but not to the responses to commands. Two message numbers of Hyperion are also possible in a target:

| Number | Event |
| --- | --- |
| `HHC00010A` | A console waits for a line. |
| `HHC00809I` | A CPU is in a wait state that no interruption can end. |

## The web server

The commands `http`, `httpport` and `httproot` control the [web server](WEB.md).

## For developers

The crate `hh-system` contains the running system:

1. `Emulator::new` makes a machine from a `MachineConfig`. `Emulator::run_steps` then adds the devices and does the commands of the configuration.
2. `Emulator::command` does a command and returns its response. `Emulator` also has a typed function for most commands. Thus a program with windows does not need to read text.
3. A `Listener` receives all news for the operator, such as console output and CPUs that stop.

One host thread owns the machine. A command that needs the full machine, such as a reset, goes to this thread. The CPUs wait during the command. Other commands, such as `i`, do not stop the CPUs.

To add a command, add a `CommandEntry` to one of the tables in `crates/hh-system/src/operator`, and add the command to this document. A test examines if this document contains all commands. A different crate can add commands with `Emulator::extend`. The web server does this.
