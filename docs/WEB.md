# Web server

This document tells you how to use the emulator with a browser. Different programs can also use the web server to get the state of the machine.

## Start the server

The server is closed, unless you start it. This command starts it on port 8081:

```
httpport 8081
```

Then open `http://localhost:8081/` in a browser on the same computer. The page shows the CPUs, the rates and the messages of the system. You can also type operator commands there.

To start the server with the machine, put the statement into the configuration file.

| Command | Function |
| --- | --- |
| `http` | Shows the state of the server. |
| `http port number [NOAUTH \| AUTH user password]` | Sets the port and the password. |
| `http root directory` | Sets the directory with your own pages. |
| `http start` | Starts the server. |
| `http stop` | Stops the server. |
| `httpport number [NOAUTH \| AUTH user password]` | Sets the port and the password, and starts the server. |
| `httproot directory` | Does the same as `http root directory`. |

Stop the server before you change the port. Give the directory before you start the server.

## Security

**CAUTION: a client can use all operator commands. Thus it can read and change files of the user who started the emulator.**

- Without a password, only programs on the same computer can connect. The address must contain `localhost`, `127.0.0.1` or `[::1]`.
- With `AUTH`, all computers can connect, and each request must contain the user and the password.
- The data and the password are not encrypted. For a connection between two computers, use a tunnel, such as SSH.
- The server refuses the requests of pages from a different site.

Hyperion permits connections from all computers without a password. This program does not.

## Your own pages

If the directory contains the file `index.html` or `hercules.html`, the server shows it as the first page. The server gives all files of the directory and its subdirectories to the clients. It does not follow links to files in different directories.

## Pages for programs

The names of these pages agree with those of Hyperion. Put `/cgi-bin/` before the name. Pages that start with `api` give JSON. They do not have all members of Hyperion, such as `percent` and `subchannel`.

| Name | Contents |
| --- | --- |
| `api/v1` | The names of the pages. |
| `api/v1/version` | The version of the program. |
| `api/v1/cpus` | The state and the registers of each CPU. |
| `api/v1/psw` | The PSW of the selected CPU. |
| `api/v1/rates` | The number of instructions (`mipsrate`) and of channel programs (`siosrate`) in one second. |
| `api/v1/devices` | The devices. |
| `api/v1/storage` | The contents of main storage. `address` is a hexadecimal address. `fullwords` is the number of words, with a maximum of 16384. |
| `api/v1/syslog` | The last messages. `msgcount` is the number of lines. `command` is an operator command that the server does first. |
| `tasks/cmd` | The response to the operator command `cmd`, in HTML. |
| `xml/rates` | The architecture and the rates in XML. |

For example, this command of a shell shows the devices:

```
curl "http://localhost:8081/cgi-bin/api/v1/syslog?command=devlist"
```

If a page of your own does a command, use the method POST. The server refuses a command with GET from a browser that does not tell where the request comes from.

These functions of Hyperion do not exist: the pages in HTML for tests, such as `debug/registers`, and the page `maxrates`.

The [control interface](CONTROL.md) has more functions for programs, and sends the events of the machine.
