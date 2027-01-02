// SPDX-License-Identifier: QPL-1.0

//! The commands that control the CPUs.

use hh_machine::{LoadOptions, Machine};
use hh_processor::signals::Order;

use super::{CommandEntry, CommandError, Context, Function, Reply, is_abbreviation, usage};
use crate::{DeviceAddress, ProgramFiles, emulator::OrderError, settings};

/// The number of registers that can contain the parameter of a program.
const PARAMETER_REGISTERS: usize = 16;

/// The commands of this module.
pub(super) const COMMANDS: &[CommandEntry] = &[
    CommandEntry {
        names: &["ipl"],
        usage: "device | file [CLEAR] [LOADPARM text] [INITRD file] [PARM text]",
        summary: "Loads a program from a device or a file and starts it.",
        function: Function::Machine(|context, machine, arguments| {
            load(context, machine, arguments, false)
        }),
    },
    CommandEntry {
        names: &["iplc"],
        usage: "device | file [LOADPARM text] [INITRD file] [PARM text]",
        summary: "Clears the machine, loads a program from a device or a file and starts it.",
        function: Function::Machine(|context, machine, arguments| {
            load(context, machine, arguments, true)
        }),
    },
    CommandEntry {
        names: &["sysreset"],
        usage: "[CLEAR | NORMAL]",
        summary: "Resets all CPUs and devices.",
        function: Function::Machine(|_, machine, arguments| match arguments {
            [] => reset(machine, false),
            [word] if word.eq_ignore_ascii_case("normal") => reset(machine, false),
            [word] if word.eq_ignore_ascii_case("clear") => reset(machine, true),
            _ => Err(usage("sysreset")),
        }),
    },
    CommandEntry {
        names: &["sysclear"],
        usage: "",
        summary: "Resets all CPUs and devices, and clears the registers and main storage.",
        function: Function::Machine(|_, machine, _| reset(machine, true)),
    },
    CommandEntry {
        names: &["start"],
        usage: "[device]",
        summary: "Starts the selected CPU, or a printer or a punch that is stopped.",
        function: Function::Direct(|context, arguments| match arguments {
            [] if context.emulator.is_operating(context.cpu)? => {
                Err(OrderError::NotStopped(context.cpu).into())
            }
            [] => order(context, Order::Start, "starts"),
            [device] => {
                let address: DeviceAddress = device.parse()?;
                context.emulator.shared().devices.start(address)?;
                Ok(vec![format!("device {address} started")])
            }
            _ => Err(usage("start")),
        }),
    },
    CommandEntry {
        names: &["stop"],
        usage: "[device]",
        summary: "Stops the selected CPU, or a printer or a punch.",
        function: Function::Direct(|context, arguments| match arguments {
            [] => order(context, Order::Stop, "stops"),
            [device] => {
                let address: DeviceAddress = device.parse()?;
                context.emulator.shared().devices.stop(address)?;
                Ok(vec![format!("device {address} stopped")])
            }
            _ => Err(usage("stop")),
        }),
    },
    CommandEntry {
        names: &["startall"],
        usage: "",
        summary: "Starts all CPUs.",
        function: Function::Direct(|context, _| order_all(context, Order::Start)),
    },
    CommandEntry {
        names: &["stopall"],
        usage: "",
        summary: "Stops all CPUs.",
        function: Function::Direct(|context, _| order_all(context, Order::Stop)),
    },
    CommandEntry {
        names: &["restart"],
        usage: "",
        summary: "Causes a restart interruption in the selected CPU.",
        function: Function::Direct(|context, _| order(context, Order::Restart, "restarts")),
    },
    CommandEntry {
        names: &["store"],
        usage: "",
        summary: "Stores the status of the selected CPU in main storage. The CPU must be stopped.",
        function: Function::Direct(|context, _| {
            if context.emulator.is_operating(context.cpu)? {
                return Err(OrderError::NotStopped(context.cpu).into());
            }
            order(context, Order::StopAndStoreStatus, "stores its status")
        }),
    },
    CommandEntry {
        names: &["ext"],
        usage: "",
        summary: "Presses the interrupt key. One CPU gets an external interruption.",
        function: Function::Direct(|context, _| {
            context.emulator.press_interrupt_key();
            Ok(vec!["the interrupt key was pressed".to_owned()])
        }),
    },
    CommandEntry {
        names: &["ssd"],
        usage: "[seconds]",
        summary: "Requests that the operating system shuts down.",
        function: Function::Direct(|context, arguments| {
            let seconds = match arguments {
                [] => 0,
                [seconds] => seconds.parse().map_err(|_| usage("ssd"))?,
                _ => return Err(usage("ssd")),
            };
            context.emulator.request_shutdown(seconds)?;
            Ok(vec!["the operating system received the request to shut down".to_owned()])
        }),
    },
    CommandEntry {
        names: &["cpu"],
        usage: "[address [command]]",
        summary: "Selects the CPU for the next commands, or for one command.",
        function: Function::Direct(select_cpu),
    },
    CommandEntry {
        names: &["qproc", "qcpu"],
        usage: "",
        summary: "Shows the state of each CPU.",
        function: Function::Machine(|_, machine, _| Ok(show_cpus(machine))),
    },
    CommandEntry {
        names: &["diag8cmd"],
        usage: "[ENABLE | DISABLE]",
        summary: "Lets programs do operator commands with the instruction DIAGNOSE.",
        function: Function::Direct(|context, arguments| {
            let is_permitted = match arguments.first() {
                Some(word) if is_abbreviation(word, "enabled", 2) => true,
                Some(word) if is_abbreviation(word, "disabled", 3) => false,
                _ => return Err(usage("diag8cmd")),
            };
            context.emulator.permit_guest_commands(is_permitted);
            Ok(Vec::new())
        }),
    },
];

/// Loads a program from a device or a file and starts it.
///
/// - `context`: the state of the command.
/// - `machine`: the machine.
/// - `arguments`: the arguments.
/// - `clear`: clear the machine before the load.
fn load(context: &Context, machine: &mut Machine, arguments: &[&str], clear: bool) -> Reply {
    let name = if clear { "iplc" } else { "ipl" };
    let Some((source, mut rest)) = arguments.split_first() else { return Err(usage(name)) };
    let mut options = LoadOptions { cpu: context.cpu, clear, registers: None };
    let (mut ram_disk, mut parameter) = (None, None);
    while let Some((word, next)) = rest.split_first() {
        rest = next;
        if is_abbreviation(word, "clear", 2) {
            options.clear = true;
        } else if is_abbreviation(word, "parm", 4) && !rest.is_empty() {
            parameter = Some(rest.join(" "));
            break;
        } else if let Some((value, next)) = rest.split_first() {
            rest = next;
            if is_abbreviation(word, "loadparm", 4) {
                let result = context.emulator.change_property(machine, "loadparm", &[value]);
                result.unwrap_or(Ok(()))?;
            } else if is_abbreviation(word, "initrd", 4) {
                ram_disk = Some(value.into());
            } else {
                return Err(usage(name));
            }
        } else {
            return Err(usage(name));
        }
    }
    let source = match source.parse::<DeviceAddress>() {
        Ok(_) if ram_disk.is_some() => return Err(usage(name)),
        Ok(address) => {
            if let Some(text) = parameter {
                options.registers = Some(parameter_registers(context, &text)?);
            }
            machine.load(address.set, address.number, options)?;
            format!("device {address}")
        }
        Err(_) => {
            let program = source.into();
            let files = ProgramFiles { program, ram_disk, command_line: parameter };
            machine.load_images(&files.read()?, options)?;
            format!("the file {source}")
        }
    };
    Ok(vec![format!("CPU {:02X} starts the program from {source}", context.cpu)])
}

/// Puts the parameter of a program into the general registers.
///
/// - `context`: the state of the command.
/// - `text`: the parameter.
fn parameter_registers(
    context: &Context,
    text: &str,
) -> Result<[u32; PARAMETER_REGISTERS], CommandError> {
    let page = settings::code_page(&context.emulator.properties())?;
    let mut text = text.to_ascii_uppercase().into_bytes();
    page.encode(&mut text);
    text.resize(PARAMETER_REGISTERS * 4, 0);
    let (words, _) = text.as_chunks::<4>();
    let mut registers = [0; PARAMETER_REGISTERS];
    for (register, word) in registers.iter_mut().zip(words) {
        *register = u32::from_be_bytes(*word);
    }
    Ok(registers)
}

/// Resets the machine.
///
/// - `machine`: the machine.
/// - `clear`: also clear the registers and main storage.
fn reset(machine: &mut Machine, clear: bool) -> Reply {
    if clear { machine.reset_clear() } else { machine.reset() }?;
    Ok(vec!["the reset is complete".to_owned()])
}

/// Gives an order to the selected CPU.
///
/// - `context`: the state of the command.
/// - `order`: the order.
/// - `text`: tells the operator what the CPU does.
fn order(context: &Context, order: Order, text: &str) -> Reply {
    context.emulator.order(context.cpu, order)?;
    Ok(vec![format!("CPU {:02X} {text}", context.cpu)])
}

/// Gives an order to all CPUs.
///
/// - `context`: the state of the command.
/// - `order`: the order.
fn order_all(context: &Context, order: Order) -> Reply {
    for cpu in context.emulator.shared().guest.signals.addresses() {
        context.emulator.order(cpu, order)?;
    }
    Ok(Vec::new())
}

/// Selects a CPU.
///
/// - `context`: the state of the command.
/// - `arguments`: the address of the CPU, and a command if the selection is only for it.
fn select_cpu(context: &Context, arguments: &[&str]) -> Reply {
    let Some((address, command)) = arguments.split_first() else {
        return Ok(vec![format!("CPU {:02X} is selected", context.cpu)]);
    };
    let cpu = u16::from_str_radix(address, 16).map_err(|_| usage("cpu"))?;
    if command.is_empty() {
        context.emulator.set_target(cpu)?;
        return Ok(Vec::new());
    }
    context.emulator.is_operating(cpu)?;
    Context { cpu, ..context.clone() }.run(&command.join(" "))
}

/// Returns a line for each CPU.
///
/// - `machine`: the machine.
fn show_cpus(machine: &Machine) -> Vec<String> {
    let signals = &machine.system().signals;
    let line = |cpu: &dyn hh_processor::Processor| {
        let address = cpu.port().address();
        let state = if signals.is_operating(address) == Some(true) { "started" } else { "stopped" };
        let count = cpu.instruction_count();
        format!("CPU {address:02X} {} {state}, {count} instructions", cpu.architecture())
    };
    machine.cpus().iter().map(|cpu| line(&**cpu)).collect()
}
