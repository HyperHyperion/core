// SPDX-License-Identifier: QPL-1.0

//! The commands that show and change the registers and main storage.

use hh_machine::Machine;
use hh_processor::Processor;
use hh_text::operand::{StorageOperand, address};

use super::{CommandEntry, CommandError, Context, Function, Reply, usage};
use crate::emulator::OrderError;
use crate::event::write_psw;
use crate::settings;

/// The number of bytes in one line of a storage display.
const LINE: u64 = 16;
/// The largest number of bytes that one command shows.
const LONGEST_DISPLAY: u64 = 64 << 10;

/// The commands of this module.
pub(super) const COMMANDS: &[CommandEntry] = &[
    CommandEntry {
        names: &["psw"],
        usage: "",
        summary: "Shows the PSW of the selected CPU.",
        function: Function::Machine(|context, machine, _| {
            let mut text = "PSW ".to_owned();
            // A text accepts all characters.
            let _ = write_psw(&mut text, &selected(context, machine)?.psw());
            Ok(vec![text])
        }),
    },
    CommandEntry {
        names: &["gpr"],
        usage: "[register=value]",
        summary: "Shows the general registers, or changes one of them.",
        function: Function::Machine(|context, machine, arguments| {
            let cpu = selected(context, machine)?;
            if let Some((register, value)) = assignment("gpr", arguments)? {
                cpu.set_general_register(register, value);
            }
            let is_long = has_long_registers(cpu);
            Ok(registers("GR", is_long, |register| cpu.general_register(register)))
        }),
    },
    CommandEntry {
        names: &["cr"],
        usage: "[register=value]",
        summary: "Shows the control registers, or changes one of them.",
        function: Function::Machine(|context, machine, arguments| {
            let cpu = selected(context, machine)?;
            if let Some((register, value)) = assignment("cr", arguments)? {
                cpu.change_control_register(register, value);
            }
            let is_long = has_long_registers(cpu);
            Ok(registers("CR", is_long, |register| cpu.control_register(register)))
        }),
    },
    CommandEntry {
        names: &["ar"],
        usage: "",
        summary: "Shows the access registers.",
        function: Function::Machine(|context, machine, _| {
            let cpu = selected(context, machine)?;
            Ok(registers("AR", false, |register| cpu.access_register(register).into()))
        }),
    },
    CommandEntry {
        names: &["fpr"],
        usage: "",
        summary: "Shows the floating-point registers.",
        function: Function::Machine(|context, machine, _| {
            let cpu = selected(context, machine)?;
            Ok(registers("FP", true, |register| cpu.float_register(register)))
        }),
    },
    CommandEntry {
        names: &["pr"],
        usage: "",
        summary: "Shows the prefix register.",
        function: Function::Machine(|context, machine, _| {
            let prefix = selected(context, machine)?.absolute_address(0);
            Ok(vec![format!("prefix {prefix:08X}")])
        }),
    },
    CommandEntry {
        names: &["r"],
        usage: "address[.length | -address | =digits]",
        summary: "Shows or changes main storage at a real address.",
        function: Function::Machine(|context, machine, arguments| {
            storage(context, machine, "r", arguments)
        }),
    },
    CommandEntry {
        names: &["abs"],
        usage: "address[.length | -address | =digits]",
        summary: "Shows or changes main storage at an absolute address.",
        function: Function::Machine(|context, machine, arguments| {
            storage(context, machine, "abs", arguments)
        }),
    },
    CommandEntry {
        names: &["ipending"],
        usage: "",
        summary: "Shows the interruptions that wait for a CPU.",
        function: Function::Direct(|context, _| {
            let guest = &context.emulator.shared().guest;
            let classes = guest.channels.pending_classes();
            let classes: Vec<_> = (0..32)
                .filter(|class| classes & 0x8000_0000 >> class != 0)
                .map(|class| class.to_string())
                .collect();
            let key = guest.has_interrupt_key().then(|| "the interrupt key".to_owned());
            let input = (!classes.is_empty())
                .then(|| format!("input/output of the classes or channels {}", classes.join(", ")));
            let lines: Vec<_> = [key, input].into_iter().flatten().collect();
            if lines.is_empty() {
                return Ok(vec!["no interruption waits".to_owned()]);
            }
            Ok(lines)
        }),
    },
];

/// Returns the selected CPU.
///
/// - `context`: the state of the command.
/// - `machine`: the machine.
fn selected<'a>(
    context: &Context,
    machine: &'a mut Machine,
) -> Result<&'a mut dyn Processor, CommandError> {
    match machine.cpus_mut().get_mut(usize::from(context.cpu)) {
        Some(cpu) => Ok(&mut **cpu),
        None => Err(OrderError::NoCpu(context.cpu).into()),
    }
}

/// Returns true if the registers of a CPU have 64 bits.
///
/// - `cpu`: the CPU.
fn has_long_registers(cpu: &dyn Processor) -> bool {
    cpu.psw().len() == 16
}

/// Reads the arguments of a command that can change a register.
///
/// - `name`: the name of the command.
/// - `arguments`: nothing, or the number of the register and its value, such as `1=0A00`.
fn assignment(name: &str, arguments: &[&str]) -> Result<Option<(usize, u64)>, CommandError> {
    if arguments.is_empty() {
        return Ok(None);
    }
    let text = arguments.concat();
    let parsed = text.split_once('=').and_then(|(register, value)| {
        let register = register.parse().ok().filter(|register| *register < 16)?;
        Some((register, address(value)?))
    });
    parsed.map(Some).ok_or_else(|| usage(name))
}

/// Shows 16 registers, with four registers in each line.
///
/// - `name`: the abbreviation of the type.
/// - `is_long`: show 64 bits, not 32.
/// - `value`: returns the value of a register.
fn registers(name: &str, is_long: bool, value: impl Fn(usize) -> u64) -> Vec<String> {
    let show = |register| {
        let value = value(register);
        if is_long {
            format!("{name}{register:02}={value:016X}")
        } else {
            format!("{name}{register:02}={:08X}", value as u32)
        }
    };
    (0..16).step_by(4).map(|first| [0, 1, 2, 3].map(|next| show(first + next)).join(" ")).collect()
}

/// Shows or changes main storage.
///
/// - `context`: the state of the command.
/// - `machine`: the machine.
/// - `name`: the name of the command: `r` for a real address, `abs` for an absolute address.
/// - `arguments`: see [`StorageOperand::parse`].
fn storage(context: &Context, machine: &mut Machine, name: &str, arguments: &[&str]) -> Reply {
    let operand = StorageOperand::parse(&arguments.concat()).ok_or_else(|| usage(name))?;
    let cpu = selected(context, machine)?;
    let prefix = cpu.absolute_address(0);
    let absolute = |address| {
        if name == "r" { cpu.absolute_address(address) } else { address }
    };
    let (start, end, data) = match operand {
        StorageOperand::Display { start, end } => (start, end, None),
        StorageOperand::Change { start, data } => {
            (start, start.saturating_add(data.len() as u64 - 1), Some(data))
        }
    };
    let end = end.min(start.saturating_add(LONGEST_DISPLAY - 1));
    // Each part is in one line. Thus it is also in one block of the prefix area.
    let parts: Vec<(u64, u64, u64)> = (start / LINE..=end / LINE)
        .map(|line| {
            let first = start.max(line * LINE);
            (first, absolute(first), end.min(line * LINE + LINE - 1) - first + 1)
        })
        .collect();

    let storage = machine.storage();
    let missing = |address: u64| format!("the address {address:X} is not in main storage");
    if let Some(data) = data {
        for &(address, absolute, length) in &parts {
            let offset = (address - start) as usize;
            let bytes = &data[offset..offset + length as usize];
            storage.write(absolute, bytes).map_err(|_| missing(address))?;
        }
    }
    let page = settings::code_page(&context.emulator.properties())?;
    let mut lines = Vec::new();
    for (address, absolute, length) in parts {
        let mut bytes = vec![0; length as usize];
        if storage.read(absolute, &mut bytes).is_err() {
            // The operator sees the part that exists.
            if lines.is_empty() {
                return Err(missing(address).into());
            }
            break;
        }
        let mut text = format!("{address:08X} ");
        let _ = write_psw(&mut text, &bytes);
        page.decode(&mut bytes);
        let characters = bytes.iter().map(|&byte| match byte {
            b' '..=b'~' => char::from(byte),
            _ => '.',
        });
        let characters: String = characters.collect();
        lines.push(format!("{text:<44} |{characters}|"));
    }
    if name == "r" && prefix != 0 {
        lines.push(format!("prefix {prefix:08X}"));
    }
    Ok(lines)
}
