# Control interface

This document tells you how a different program can control the emulator. An example is a program with windows. The version of this protocol is 1.

## Open the interface

The interface is closed, unless you use the option `--control`:

| Option | Client |
| --- | --- |
| `--control stdio` | The program that starts the emulator. It uses the standard input and the standard output of the emulator. |
| `--control /path/of/socket` | All programs of the same user. Windows does not have this function. |
| `--control 4000` | All programs on this computer that know the token. |
| `--control HOST:PORT` | All programs that can connect to this address and know the token. |

For a port, put the token into the environment variable `HYPERHYPERION_CONTROL_TOKEN` before you start the emulator. The token must have 16 or more characters.

**CAUTION: a client can use all operator commands. Thus it can read and change files of the user who started the emulator.** The data on a port are not encrypted. For a connection between two computers, use a tunnel, such as SSH.

With `stdio`, the emulator has no window. It ends when the client closes the standard input. Error messages of the start go to the standard error output.

## Messages

Each message is a JSON-RPC 2.0 object in one line. The character set is UTF-8. A request can have a maximum of 1 MiB.

The emulator does the requests of one client in their sequence. Thus a long command delays the next response. Events continue to come. If this is a problem, open a second connection.

A client must ignore the members of an object that it does not know. New versions of the emulator can add members, methods and event types without a new version number.

First, call `hello`:

```json
{"jsonrpc":"2.0","id":1,"method":"hello","params":{"version":1,"token":"0123456789abcdef"}}
{"jsonrpc":"2.0","id":1,"result":{"version":1,"program":"HyperHyperion","program_version":"0.1.0","uptime":12,"last_event":4}}
```

Then the client can call all methods:

```json
{"jsonrpc":"2.0","id":2,"method":"command","params":{"line":"ipl 0150"}}
{"jsonrpc":"2.0","id":2,"result":["CPU 00 starts the program from device 0:0150"]}
```

## Methods

| Method | Parameters | Result |
| --- | --- | --- |
| `hello` | `version`: the version of the protocol. `token`: the token, if the interface uses one. | `version`, `program`, `program_version`, `uptime` in seconds, and `last_event`, the number of the last event |
| `subscribe` | `after`: the number of the last event that the client knows. Without it, only new events come. Zero gives all events that the emulator keeps. | `after`. Then the events come. |
| `command` | `line`: an [operator command](OPERATOR.md). | A list of lines |
| `commands` | None | A list of all operator commands: `names`, `usage` and `summary` |
| `cpus` | None | A list of CPUs: `cpu`, `architecture`, `started`, `instructions` and `psw` |
| `registers` | `cpu`: the address of the CPU. | `general`, `control`, `access` and `float` with 16 registers each, and `prefix` |
| `devices` | None | A list of devices: `device`, `class`, `type`, `description`, `enabled`, and `console`, which is true for a console in the window of the operator |
| `properties` | None | The properties, with the names of a [configuration file](CONFIGURATION.md) |
| `type` | `device`: a console in the window of the operator. `text`: the line. | `null` |
| `send` | `text`: a command for the operating system, through the service processor. `urgent`: true for an urgent command. | `null` |

Registers and PSWs are text with hexadecimal digits, because a number in JavaScript cannot contain 64 bits.

`cpus` and `registers` stop the CPUs for a short time. Do not call them more than some times each second.

`cpu` selects the CPU for the next commands of all clients and of the window. To select a CPU for one command only, use a line such as `cpu 1 restart`.

## Events

After `subscribe`, the emulator sends a notification for each event:

```json
{"jsonrpc":"2.0","method":"event","params":{"number":5,"time":1798849488168,"type":"printed","text":"IEE136I LOCAL TIME","device":"0:0009"}}
```

`number` increases by one with each event. `time` is the number of milliseconds after the start of 1970, UTC.

| Type | Meaning | Other members |
| --- | --- | --- |
| `message` | A message of the emulator | |
| `error` | Something was not successful. | |
| `system` | A message of the operating system, through the service processor | |
| `printed` | A program printed a line on a console in the window of the operator. | `device` |
| `asked` | A program waits for a line from this console. Use `type` to answer. | `device` |
| `rang` | A program used the bell of this console. | `device` |
| `halted` | A CPU cannot continue. | `cpu`, `psw` |
| `ended` | The system ended. This is the last event. | |

Each event has a member `text` that you can show to the user.

The emulator keeps the last 10,000 events. If the client reads too slowly, it does not get all events. Then a notification `lost` tells their number in `count`.

If the connection ends, connect again and call `subscribe` with the number of the last event that you have.

## Errors

| Code | Meaning | Is the connection still open? |
| --- | --- | --- |
| `-32700` | The line is not JSON. | Yes, but not before `hello` |
| `-32600` | The JSON is not a request. | Yes, but not before `hello` |
| `-32601` | The method does not exist. | Yes |
| `-32602` | The parameters are not correct. | Yes, but not before `hello` |
| `1` | The emulator did not do the function. `message` tells the reason. | Yes |
| `2` | The token is not correct, or the first method is not `hello`. | No |
| `3` | The system ended. | No |

The first request must come in 10 seconds. A maximum of 32 clients can connect at the same time.

## For developers

The crate `hh-control` contains the interface. It uses only the functions of `hh-system`, as the command-line program does. Its own types in `protocol.rs` describe the messages. Thus a change of the emulator does not change the protocol accidentally.

To add a method, add an element to `METHODS` in `methods.rs`, and a row to the table in this document.
