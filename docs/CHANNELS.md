# Channel design

This document tells you how the channel subsystem operates and how to add a device.

## Crate

The crate `hh-channel` contains the channel subsystem. It uses `hh-storage`. It knows nothing about the CPU or about the devices.

| Type | Function |
| --- | --- |
| `ChannelSubsystem` | Holds all subchannels and the queue of interruptions. |
| `Subchannel` | Does the functions that the guest program requests: start, resume, halt, clear, cancel, test, store and modify. |
| `ControlUnit` | The trait that each device implements. |
| `Transfer` | Moves the data of one command between a device and main storage. |
| `DeviceLine` | Lets a device ask for attention. |

`ChannelMode` selects the channels of S/370, ESA/390 or z/Architecture. It sets the size of the blocks that a storage key controls, the largest data address, and the classes of the interruptions.

## Execution of a channel program

1. `Subchannel::start` examines the state of the subchannel and puts the channel program in a queue.
2. A host thread gets the channel program from the queue. If all host threads are busy, the channel subsystem starts a new one. Thus a device that waits does not stop the other devices, and a CPU does not wait for a device.
3. The host thread fetches one command and examines it.
4. `ControlUnit::perform` does the command. The control unit moves the data with `Transfer`.
5. If the command has the chain flag and there is no error, the host thread continues with step 3.
6. The host thread stores the status and puts the subchannel in the queue of interruptions.
7. A CPU gets the interruption with `ChannelSubsystem::accept_interruption`. `pending_classes` returns one bit for each class that has an interruption, and the CPU can read it quickly.

A subchannel is in the queue of interruptions one time at most. After a CPU accepts an interruption, the subchannel does not go into the queue again until the program tests it.

## Channels of S/370

An S/370 program uses a device number, not a subchannel. `Subchannel` has four functions for it: `start_io`, `resume_io`, `test_io` and `halt_io`. They return an `Answer`, which contains the condition code and the status that the CPU stores as the channel status word. An accepted interruption also gives its status to the CPU immediately.

`SIO` examines the first command on the CPU thread. If the command is not correct, the program gets the status with condition code 1, and there is no interruption. `SIOF` does not examine the command.

Each CPU uses the channels of one channel set. `ChannelSets` contains the CPU of each set. At the start, CPU 0 has set 0, CPU 1 has set 1, and so on.

## End of a run

`ChannelSubsystem::is_busy` tells if a channel program runs. The machine uses it to find if a CPU that waits can still get an interruption. The channel subsystem calls its listener for a new interruption, and when the last channel program ends.

## Movement of data

A control unit does not know how the program divides its storage. It calls `put` or `take` one or more times for one command. `Transfer` does this work:

- It continues with the next command of a data chain.
- It fetches the indirect address words and the modified indirect address words.
- It examines the storage keys and the address limit.
- It counts the bytes, and finds an incorrect length.

The data go directly between the buffer of the device and main storage, with host vector instructions. There is no buffer between them.

## How to add a device

1. Make a type that implements `ControlUnit`.
2. In `execute`, do the commands of the device. Return `UnitStatus::COMPLETE` if the command was successful. For an error, return the result of `Sense::fail`.
3. In `is_immediate`, return true for each command that does not move data.
4. In `identifier`, return the answer to the command `SENSE ID`.
5. If a command waits, use `Transfer::wait`. It returns true if the program halts the operation. The command must then end.
6. Make a `DeviceLine`. Give it and the device to `ChannelSubsystem::attach`. The device uses a copy of the line to ask for attention. If the device must always know that the program halted or cleared the subchannel, give a function to `DeviceLine::on_reset`.

The trait contains the commands `NO OPERATION`, `SENSE` and `SENSE ID`. A device can replace them. [Devices](DEVICES.md) tells you how to make a device that the configuration can use.

## Channel reports

A channel report tells the operating system that a device is new, different or removed, or that the reset of a channel path ended. `attach`, `detach` and `reset_path` put a report in a queue. `next_report` removes one word of it, for the instruction `STCRW`.

`has_new_report` tells a CPU that it must do a machine-check interruption. Only one CPU gets this interruption, because `accept_report` returns true only one time. A reset removes all reports. Thus an operating system gets no reports about the devices from before its start.

S/370 has no channel reports.

## Differences from Hyperion

- The second word of a channel report contains the subchannel set, as the architecture tells. Hyperion puts half of this number in a different place.
- Hyperion copies the data of a command through a buffer in each device. HyperHyperion does not.
- In Hyperion, each device that reads records examines if a command continues a data chain. In HyperHyperion, only `Transfer` does this.
- In Hyperion, a write command that does not use all its data never has an incorrect length. In HyperHyperion it has one, as the architecture tells.
- If a program halts or clears a subchannel while a device does a command, the status is pending after the device stops. In Hyperion the status is pending immediately, although the device continues.
- A command with a data chain and a count of zero is a program check in both command formats.
- `SIO` with an incorrect first command gives condition code 1 and no interruption. Hyperion gives condition code 0, and then an interruption.
- `HIO` for a device that operates always gives condition code 1 and status bytes of zero. In Hyperion, most devices give condition code 2.
- A device cannot ask for attention while its channel program is suspended. It must try again later.

## Speed

To measure the speed, use this command:

```sh
cargo run --release -p hh-channel --example speed
```

These results are from a virtual machine with four CPUs:

| Channel program | Time |
| --- | --- |
| One command without data | 19 microseconds |
| 1001 commands without data | 74 microseconds |
| A read command for a track of 56,664 bytes | 23 microseconds |
| 1001 read commands for 80 bytes each | 127 microseconds |

Most of the time for a short channel program is the time in which the host starts a thread that waits.

## Not complete

- The times in the channel measurement block. The channel subsystem only counts the channel programs.
- The instruction `CHSC`
- Interpretive execution with I/O
