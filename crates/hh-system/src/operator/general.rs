// SPDX-License-Identifier: QPL-1.0

//! The commands for the system and for the operator.

use std::time::Duration;
use std::{fs, thread};

use super::{CommandEntry, Context, Function, Origin, Reply, find, usage};
use crate::Event;

/// The largest number of scripts that can contain each other.
const DEEPEST_SCRIPT: usize = 10;
/// The longest pause, in seconds.
const LONGEST_PAUSE: f64 = 999.0;

/// The commands of this module.
pub(super) const COMMANDS: &[CommandEntry] = &[
    CommandEntry {
        names: &["help"],
        usage: "[command]",
        summary: "Shows the commands.",
        function: Function::Direct(help),
    },
    CommandEntry {
        names: &["quit", "exit"],
        usage: "",
        summary: "Ends the system.",
        function: Function::Direct(|context, _| {
            let emulator = context.emulator.clone();
            if context.origin == Origin::Operator {
                emulator.end();
                return Ok(Vec::new());
            }
            // The system cannot end while the CPU waits for the response.
            let thread = thread::Builder::new().name("end".to_owned());
            thread.spawn(move || emulator.end()).map_err(|error| error.to_string())?;
            Ok(Vec::new())
        }),
    },
    CommandEntry {
        names: &["version"],
        usage: "",
        summary: "Shows the version of the program.",
        function: Function::Direct(|_, _| {
            Ok(vec![format!("HyperHyperion {}", env!("CARGO_PKG_VERSION"))])
        }),
    },
    CommandEntry {
        names: &["uptime"],
        usage: "",
        summary: "Shows the time since the start of the system.",
        function: Function::Direct(|context, _| {
            let seconds = context.emulator.uptime().as_secs();
            let (minutes, hours) = (seconds / 60, seconds / 3600);
            let (days, hours) = (hours / 24, hours % 24);
            let time = format!("{hours:02}:{:02}:{:02}", minutes % 60, seconds % 60);
            Ok(vec![format!("the system started {days} days {time} ago")])
        }),
    },
    CommandEntry {
        names: &["message", "msg", "msgnoh"],
        usage: "text",
        summary: "Shows a text to the operator.",
        function: Function::Text(|context, text| {
            context.emulator.tell(Event::Message(text.to_owned()));
            Ok(Vec::new())
        }),
    },
    CommandEntry {
        names: &["hao"],
        usage: "TGT expression | CMD command | LIST | DEL number | CLEAR",
        summary: "Changes the rules of the automatic operator.",
        function: Function::Text(automatic),
    },
    CommandEntry {
        names: &["defsym"],
        usage: "[name [value]]",
        summary: "Defines a symbol, or shows all symbols.",
        function: Function::Direct(|context, arguments| {
            let symbols = context.emulator.symbols();
            match arguments {
                [] => {
                    let all = symbols.all().into_iter();
                    return Ok(all.map(|(name, value)| format!("{name}={value}")).collect());
                }
                [name] => symbols.define(*name, ""),
                [name, value] => symbols.define(*name, *value),
                _ => return Err(usage("defsym")),
            }
            Ok(Vec::new())
        }),
    },
    CommandEntry {
        names: &["delsym"],
        usage: "name",
        summary: "Removes a symbol.",
        function: Function::Direct(|context, arguments| match arguments {
            [name] if context.emulator.symbols().remove(name) => Ok(Vec::new()),
            [name] => Err(format!("the symbol {name} does not exist").into()),
            _ => Err(usage("delsym")),
        }),
    },
    CommandEntry {
        names: &["pause"],
        usage: "seconds",
        summary: "Waits before the next command of a script.",
        function: Function::Direct(|_, arguments| {
            let seconds = arguments.first().and_then(|text| text.parse::<f64>().ok());
            let seconds = seconds.filter(|seconds| (0.0..=LONGEST_PAUSE).contains(seconds));
            thread::sleep(Duration::from_secs_f64(seconds.ok_or_else(|| usage("pause"))?));
            Ok(Vec::new())
        }),
    },
    CommandEntry {
        names: &["script"],
        usage: "file",
        summary: "Does the commands in a file.",
        function: Function::Direct(script),
    },
];

/// Shows all commands, or the description of one of them.
///
/// - `context`: the state of the command.
/// - `arguments`: nothing, or the name of a command.
fn help(context: &Context, arguments: &[&str]) -> Reply {
    let Some(name) = arguments.first() else {
        let mut lines: Vec<String> = context
            .emulator
            .commands()
            .iter()
            .map(|info| format!("{:<10} {}", info.names[0], info.summary))
            .collect();
        lines.sort();
        lines.push("Type \"help\" and the name of a command to see its arguments.".to_owned());
        return Ok(lines);
    };
    let entry = find(name)
        .map(CommandEntry::info)
        .or_else(|| Some(context.extension(name)?.1))
        .ok_or_else(|| format!("the command {name:?} does not exist"))?;
    let mut lines = vec![format!("{} {}", entry.names[0], entry.usage), entry.summary.to_owned()];
    if entry.names.len() > 1 {
        lines.push(format!("Other names: {}", entry.names[1..].join(", ")));
    }
    Ok(lines)
}

/// Changes or shows the rules of the automatic operator.
///
/// - `context`: the state of the command.
/// - `text`: the function and its argument.
fn automatic(context: &Context, text: &str) -> Reply {
    let operator = &context.emulator.shared().operator;
    let (function, argument) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    let argument = argument.trim_start();
    let added = |index| Ok(vec![format!("this is rule {index:02}")]);
    match (function.to_ascii_lowercase().as_str(), argument) {
        ("tgt", target) => added(operator.add_target(target)?),
        ("cmd", command) => added(operator.add_command(command)?),
        ("list", "") => Ok(operator.list()),
        ("clear", "") => {
            operator.clear();
            Ok(Vec::new())
        }
        ("del", number) => {
            operator.remove(number.parse().map_err(|_| usage("hao"))?)?;
            Ok(Vec::new())
        }
        _ => Err(usage("hao")),
    }
}

/// Does the commands in a file. The operator sees each comment that starts with `*`. The operator sees each response immediately. The script
/// continues after a command that was not successful.
///
/// - `context`: the state of the command.
/// - `arguments`: the name of the file.
fn script(context: &Context, arguments: &[&str]) -> Reply {
    let [name] = arguments else { return Err(usage("script")) };
    if context.depth >= DEEPEST_SCRIPT {
        return Err(format!("more than {DEEPEST_SCRIPT} scripts contain each other").into());
    }
    let text = fs::read_to_string(name).map_err(|error| format!("{name}: {error}"))?;
    let inner = Context { depth: context.depth + 1, ..context.clone() };
    for (number, line) in (1..).zip(text.lines()) {
        if line.starts_with('*') {
            context.emulator.tell(Event::Message(line.to_owned()));
        }
        match inner.run(&context.emulator.symbols().resolve(line)) {
            Ok(lines) => {
                lines.into_iter().for_each(|line| context.emulator.tell(Event::Message(line)));
            }
            Err(error) => {
                let text = format!("{name}, line {number}: {error}");
                context.emulator.tell(Event::Error(text));
            }
        }
    }
    Ok(Vec::new())
}
