// SPDX-License-Identifier: QPL-1.0
// SCRIPT.C     (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright Jan Jaeger,   1999-2012
//              (C) Copyright Ivan Warren, 2003-2012
//              (C) Copyright "Fish" (David B. Trout), 2002-2012
//              (C) Copyright TurboHercules, SAS 2010-2011
// HSCMISC.C    (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright Jan Jaeger, 1999-2012
//              (C) and others 2013-2024
// LOADMEM.C    (C) Copyright Roger Bowler, 1999
//              (C) Copyright Paul Leisy, 2001
//              (C) Copyright TurboHercules SAS, 2010-2012
// Translated to Rust from script.c, hscmisc.c and loadmem.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Reads a test script and does its commands on a machine.

use std::array;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use hh_machine::{Architecture, Machine};
use hh_processor::system::{Identity, Partition};
use hh_processor::{Event, Exit, Observer};
use hh_storage::MainStorage;
use hh_text::operand::{StorageOperand, address, without_comment};

use crate::judge::{Judge, Verdict};
use crate::{Unsupported, storage_size};

/// The time limit if `runtest` does not give one, in seconds.
const DEFAULT_SECONDS: f64 = 30.0;
/// The runner multiplies each time limit by this factor, as `runtest` does.
const TIME_FACTOR: f64 = 2.0;
/// The smallest time limit in seconds, for a host that is very busy.
const MIN_SECONDS: f64 = 2.0;
/// The size of a page in a storage display.
const PAGE_SIZE: u64 = 0x1000;
/// The number of bytes in one line of a storage display.
const LINE_SIZE: u64 = 16;

/// The result of one script.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// All results are correct.
    Passed,
    /// The results are not correct.
    Failed(Verdict),
    /// The script uses a function that this version does not contain.
    Unsupported {
        /// The line number in the script.
        line: usize,
        /// The function.
        reason: Unsupported,
    },
}

/// Runs one script on a new machine.
///
/// - `path`: the script. Its directory is the value of the symbol `testpath`.
pub fn run_file(path: &Path) -> Outcome {
    let mut runner = match Runner::new() {
        Ok(runner) => runner,
        Err(reason) => return Outcome::Unsupported { line: 0, reason },
    };
    let directory = path.parent().unwrap_or(Path::new("."));
    runner.symbols.insert("testpath".to_owned(), directory.display().to_string());
    if let Err(reason) = runner.script(path) {
        return Outcome::Unsupported { line: runner.line, reason };
    }
    let verdict = runner.judge.finish();
    if verdict.failures.is_empty() && verdict.completed > 0 {
        Outcome::Passed
    } else {
        Outcome::Failed(verdict)
    }
}

/// A program interruption.
#[derive(Clone, Copy)]
struct Interruption {
    code: u16,
    /// The length of the instruction, in bytes.
    length: u8,
    /// The address after the instruction.
    address: u64,
}

/// Keeps the last program interruption, and the commands that the program uses. The command
/// `ostailor` selects the codes, and the command `diag8cmd` permits commands.
struct ProgramRecorder {
    /// The bit `1 << (code - 1)` is one for each code that the recorder keeps.
    mask: u64,
    last: Option<Interruption>,
    /// The program is permitted to use commands.
    permits_commands: bool,
    /// The commands that the program used. Usually they are error messages.
    commands: Vec<String>,
}

impl ProgramRecorder {
    /// The codes that a usual operating system does not cause as an error:
    /// translation exceptions, trace table, space switch and monitor event.
    const DEFAULT: u64 = !(1 << 0x0F | 1 << 0x10 | 1 << 0x15 | 1 << 0x1B | 1 << 0x3F);
}

impl Observer for ProgramRecorder {
    fn event(&mut self, event: Event) {
        let Event::ProgramInterruption { code, length, address } = event;
        let number = code & 0xFF;
        if number != 0 && self.mask >> ((number - 1) & 0x3F) & 1 != 0 {
            self.last = Some(Interruption { code, length, address });
        }
    }

    /// Keeps the command. The response has no characters.
    ///
    /// - `command`: the command.
    fn command(&mut self, command: &str) -> Option<String> {
        self.permits_commands.then(|| {
            self.commands.push(command.trim_end().to_owned());
            String::new()
        })
    }
}

/// Does the lines of one script.
struct Runner {
    machine: Machine,
    programs: Arc<Mutex<ProgramRecorder>>,
    symbols: HashMap<String, String>,
    judge: Judge,
    line: usize,
    /// The actions that a script does while the program runs.
    background: Vec<Action>,
}

/// An action of a script that runs at the same time as the program.
enum Action {
    /// Waits.
    Pause(Duration),
    /// Writes bytes to an absolute address.
    Write(u64, Vec<u8>),
}

impl Runner {
    /// Makes a runner with a new machine.
    fn new() -> Result<Self, Unsupported> {
        let recorder = ProgramRecorder {
            mask: ProgramRecorder::DEFAULT,
            last: None,
            permits_commands: false,
            commands: Vec::new(),
        };
        let programs = Arc::new(Mutex::new(recorder));
        let machine = Machine::new(programs.clone()).map_err(unsupported)?;
        Ok(Self {
            machine,
            programs,
            symbols: HashMap::new(),
            judge: Judge::default(),
            line: 0,
            background: Vec::new(),
        })
    }

    /// Does all lines of a file.
    ///
    /// - `path`: the file.
    fn script(&mut self, path: &Path) -> Result<(), Unsupported> {
        let bytes = fs::read(path).map_err(|e| unsupported(format!("{}: {e}", path.display())))?;
        for (index, line) in String::from_utf8_lossy(&bytes).lines().enumerate() {
            self.line = index + 1;
            self.judge.set_line(self.line);
            let line = self.replace_symbols(line.trim());
            let (name, rest) = line.split_once(char::is_whitespace).unwrap_or((&line, ""));
            if name.starts_with('*') {
                // A line with one asterisk is a comment.
                if name.len() > 1 && !name.starts_with("**") {
                    self.judge.order(name, rest.trim())?;
                }
            } else if !name.is_empty() && !name.starts_with('#') {
                self.command(&name.to_ascii_lowercase(), rest.trim())?;
            }
        }
        Ok(())
    }

    /// Replaces each `$(name)` with the value of the symbol. A symbol that does
    /// not exist stays in the line.
    ///
    /// - `line`: the line from the script.
    fn replace_symbols(&self, line: &str) -> String {
        let mut result = String::new();
        let mut rest = line;
        while let Some(start) = rest.find("$(") {
            let Some(length) = rest[start..].find(')') else { break };
            let end = start + length + 1;
            let value = self.symbols.get(&rest[start + 2..end - 1]);
            result.push_str(&rest[..start]);
            result.push_str(value.map_or(&rest[start..end], String::as_str));
            rest = &rest[end..];
        }
        result + rest
    }

    /// Does an operator command.
    ///
    /// - `name`: the command, in lowercase.
    /// - `rest`: the remainder of the line.
    fn command(&mut self, name: &str, rest: &str) -> Result<(), Unsupported> {
        let arguments = arguments(rest);
        let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
        match (name, &arguments[..]) {
            ("sysclear", []) | ("sysreset", ["clear"]) => {
                self.machine.reset_clear().map_err(unsupported)
            }
            ("sysreset", []) => self.machine.reset().map_err(unsupported),
            ("archlvl" | "archmode", [name]) => {
                let architecture: Architecture = name.parse().map_err(unsupported)?;
                self.machine.set_architecture(architecture).map_err(unsupported)
            }
            ("mainsize", [size]) => {
                let size = storage_size(size)
                    .ok_or_else(|| Unsupported(format!("main storage size {size}")))?;
                self.machine.set_storage_size(size).map_err(unsupported)
            }
            ("loadcore", [file]) => self.load(Path::new(file), 0),
            ("loadcore", [file, place]) => {
                let place =
                    address(place).ok_or_else(|| Unsupported(format!("address {place}")))?;
                self.load(Path::new(file), place)
            }
            ("r", _) => self.storage(rest, |machine, real| machine.cpu().absolute_address(real)),
            ("abs", _) => self.storage(rest, |_, absolute| absolute),
            ("gpr", []) => {
                let cpu = self.machine.cpu();
                self.judge.registers(array::from_fn(|number| cpu.general_register(number)));
                Ok(())
            }
            // The scripts use this command only when address translation is off.
            ("v", _) => {
                self.storage(rest, |machine, address| machine.cpu().absolute_address(address))
            }
            ("cr", change) => self.control_register(change),
            ("runtest", arguments) => self.run_test(arguments),
            ("defsym", [name, value]) => {
                self.symbols.insert((*name).to_owned(), (*value).to_owned());
                Ok(())
            }
            ("script", [file]) => {
                let line = self.line;
                self.script(Path::new(file))?;
                self.line = line;
                Ok(())
            }
            ("script", [file, "&"]) => self.background_script(Path::new(file)),
            ("ostailor", [system]) => {
                self.programs().mask = match *system {
                    "null" => u64::MAX,
                    "quiet" => 0,
                    "default" => ProgramRecorder::DEFAULT,
                    _ => return Err(Unsupported(format!("ostailor {system}"))),
                };
                Ok(())
            }
            ("diag8cmd", options) => {
                self.programs().permits_commands = options.contains(&"enable");
                Ok(())
            }
            ("numcpu", [count]) => {
                let count = count.parse().map_err(unsupported)?;
                self.machine.set_cpu_count(count).map_err(unsupported)
            }
            (
                "cpuverid" | "cpumodel" | "cpuserial" | "lparnum" | "cpuidfmt",
                [value, options @ ..],
            ) => self.change_identity(name, value, options),
            // All CPUs are stopped between two tests.
            ("stopall", []) => Ok(()),
            // Messages do not change a result, and no order uses these displays.
            ("msglvl" | "msglevel" | "psw" | "ipending" | "qcpuid", _) | ("cpu", [_, "clocks"]) => {
                Ok(())
            }
            _ => Err(Unsupported(format!("the command {name} {}", without_comment(rest)))),
        }
    }

    /// Changes the numbers that identify the machine to the program.
    ///
    /// - `name`: the command.
    /// - `value`: the number. It is hexadecimal, but the format of the identification is one
    ///   decimal digit. The partition number can also be `BASIC`.
    /// - `options`: the word `FORCE`, which shows the version code in z/Architecture.
    fn change_identity(
        &mut self,
        name: &str,
        value: &str,
        options: &[&str],
    ) -> Result<(), Unsupported> {
        let mut identity = Identity::clone(&self.machine.identity());
        if name == "lparnum" && value.eq_ignore_ascii_case("basic") {
            identity.partition = None;
        } else {
            let number = u32::from_str_radix(value, 16).map_err(unsupported)?;
            match (name, &mut identity.partition) {
                ("cpuserial", _) => identity.serial = number,
                ("cpumodel", _) => identity.machine_type = number as u16,
                ("cpuverid", _) => {
                    identity.version = number as u8;
                    identity.always_has_version =
                        options.iter().any(|option| option.eq_ignore_ascii_case("force"));
                }
                ("lparnum", partition) => {
                    let partition = partition.get_or_insert_with(|| Partition {
                        number: 0,
                        name: "HERCULES".to_owned(),
                        has_long_number: false,
                    });
                    partition.number = number as u16;
                }
                (_, Some(partition)) => partition.has_long_number = number != 0,
                (_, None) => {}
            }
        }
        self.machine.set_identity(identity);
        Ok(())
    }

    /// Changes a control register, if requested, and shows all control registers.
    ///
    /// - `change`: nothing, or `register=value`. The register is decimal, and the value is
    ///   hexadecimal.
    fn control_register(&mut self, change: &[&str]) -> Result<(), Unsupported> {
        if let [change] = change {
            let (register, value) =
                change.split_once('=').ok_or_else(|| Unsupported(format!("cr {change}")))?;
            let register = register.parse().ok().filter(|&register| register < 16);
            let register = register.ok_or_else(|| Unsupported(format!("cr {change}")))?;
            let value = u64::from_str_radix(value, 16).map_err(unsupported)?;
            self.machine.cpu_mut().change_control_register(register, value);
        }
        let cpu = self.machine.cpu();
        self.judge.control_registers(array::from_fn(|number| cpu.control_register(number)));
        Ok(())
    }

    /// Reads a script that runs at the same time as the program. Such a script can only
    /// wait and change main storage.
    ///
    /// - `path`: the file.
    fn background_script(&mut self, path: &Path) -> Result<(), Unsupported> {
        let text = fs::read_to_string(path)
            .map_err(|e| unsupported(format!("{}: {e}", path.display())))?;
        for line in text.lines() {
            let line = self.replace_symbols(without_comment(line).trim());
            let (name, rest) = line.split_once(char::is_whitespace).unwrap_or((&line, ""));
            let action = match (name, StorageOperand::parse(rest)) {
                ("", _) => continue,
                ("pause", _) => {
                    let seconds = rest.trim().parse().map_err(unsupported)?;
                    Action::Pause(Duration::try_from_secs_f64(seconds).map_err(unsupported)?)
                }
                ("r", Some(StorageOperand::Change { start, data })) => {
                    Action::Write(self.machine.cpu().absolute_address(start), data)
                }
                _ => return Err(Unsupported(format!("the line {line} at the same time"))),
            };
            self.background.push(action);
        }
        Ok(())
    }

    /// Returns the recorder of program interruptions.
    fn programs(&self) -> MutexGuard<'_, ProgramRecorder> {
        self.programs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Writes a file to main storage.
    ///
    /// - `file`: the file, which contains an image of storage.
    /// - `address`: the absolute address of the first byte.
    fn load(&self, file: &Path, address: u64) -> Result<(), Unsupported> {
        let image = fs::read(file).map_err(|e| unsupported(format!("{}: {e}", file.display())))?;
        self.machine.storage().write(address, &image).map_err(unsupported)
    }

    /// Changes or shows main storage. After a change, the display shows the new
    /// bytes.
    ///
    /// - `operand`: the operand of the command.
    /// - `absolute`: changes an address into an absolute address.
    fn storage(
        &mut self,
        operand: &str,
        absolute: impl Fn(&Machine, u64) -> u64,
    ) -> Result<(), Unsupported> {
        let parsed = StorageOperand::parse(operand)
            .ok_or_else(|| Unsupported(format!("the storage operand {operand}")))?;
        let storage = self.machine.storage();
        let (start, end) = match parsed {
            StorageOperand::Display { start, end } => (start, end),
            StorageOperand::Change { start, data } => {
                for (address, byte) in (start..).zip(&data) {
                    let address = absolute(&self.machine, address);
                    storage.write(address, &[*byte]).map_err(unsupported)?;
                }
                (start, start + data.len() as u64 - 1)
            }
        };
        // The judge examines only the last line of the display.
        let start = start.max(end & !(LINE_SIZE - 1));
        let page = absolute(&self.machine, end & !(PAGE_SIZE - 1));
        let mut line = vec![0; (end - start + 1) as usize];
        storage.read(page + start % PAGE_SIZE, &mut line).map_err(unsupported)?;
        let key = storage.keys().get(page, self.machine.architecture().key_block());
        self.judge.storage(line, key.bits());
        Ok(())
    }

    /// Starts the first CPU and waits until all CPUs stop, or until the time limit.
    ///
    /// - `arguments`: a start method and a time limit in seconds. Both are
    ///   optional.
    fn run_test(&mut self, arguments: &[&str]) -> Result<(), Unsupported> {
        let is_word = |text: &&&str| text.starts_with(|c: char| c.is_ascii_alphabetic());
        let method = arguments.first().filter(is_word).copied();
        let seconds = match &arguments[usize::from(method.is_some())..] {
            [] => DEFAULT_SECONDS,
            [seconds] => seconds.parse().map_err(unsupported)?,
            _ => return Err(Unsupported(format!("runtest {}", arguments.join(" ")))),
        };
        let limit = Duration::try_from_secs_f64((seconds * TIME_FACTOR).max(MIN_SECONDS))
            .map_err(unsupported)?;

        match method {
            Some("start") => self.machine.cpu_mut().start(),
            Some("restart") | None => self.machine.cpu_mut().restart(),
            Some(old_psw) => {
                self.copy_old_psw(old_psw)?;
                self.machine.cpu_mut().restart();
            }
        }
        let actions = std::mem::take(&mut self.background);
        let storage = Arc::clone(self.machine.storage());
        let exits = thread::scope(|scope| {
            scope.spawn(move || perform(&actions, &storage));
            self.machine.run(limit)
        });

        let (program, commands) = {
            let mut programs = self.programs();
            (programs.last.take(), std::mem::take(&mut programs.commands))
        };
        self.judge.commands(commands);
        if let Some(interruption) = program {
            let instruction = self.instruction(interruption);
            self.judge.program_interruption(interruption.code, instruction);
        }
        for (exit, cpu) in exits.into_iter().zip(self.machine.cpus()) {
            match exit {
                Exit::Stopped => {}
                Exit::Wait { interruptible: false } => self.judge.wait_state(&cpu.psw()),
                Exit::ProgramLoop => self.judge.program_loop(),
                Exit::Budget | Exit::Wait { interruptible: true } => self.judge.timeout(),
                // The machine does this change, and does not return the exit.
                Exit::ChangeMode(_) | Exit::Restart(_) => {}
                Exit::Unsupported(function) => return Err(Unsupported(function.to_owned())),
            }
        }
        Ok(())
    }

    /// Returns the instruction that caused a program interruption. The result is
    /// empty if main storage does not contain the instruction.
    ///
    /// - `interruption`: the interruption.
    fn instruction(&self, interruption: Interruption) -> Vec<u8> {
        let Interruption { length, address, .. } = interruption;
        let mut bytes = vec![0; length.into()];
        let start = self.machine.cpu().absolute_address(address.wrapping_sub(length.into()));
        match self.machine.storage().read(start, &mut bytes) {
            Ok(()) => bytes,
            Err(_) => Vec::new(),
        }
    }

    /// Copies an old PSW to the restart new PSW. Thus the program continues after
    /// an interruption.
    ///
    /// - `class`: the class of the interruption.
    fn copy_old_psw(&self, class: &str) -> Result<(), Unsupported> {
        const CLASSES: [&str; 5] = ["external", "svc", "program", "machine", "io"];
        let index = CLASSES
            .iter()
            .position(|name| name.eq_ignore_ascii_case(class))
            .ok_or_else(|| Unsupported(format!("runtest {class}")))?;
        let (first, length, restart) = match self.machine.architecture() {
            Architecture::ZArch => (0x130, 16, 0x1A0),
            Architecture::S370 | Architecture::Esa390 => (0x18, 8, 0),
        };
        let prefix = self.machine.cpu().absolute_address(0);
        let mut psw = vec![0; length];
        let storage = self.machine.storage();
        storage.read(prefix + first + (index * length) as u64, &mut psw).map_err(unsupported)?;
        storage.write(prefix + restart, &psw).map_err(unsupported)
    }
}

/// Does the actions of a script at the same time as the program.
///
/// - `actions`: the actions.
/// - `storage`: main storage.
fn perform(actions: &[Action], storage: &MainStorage) {
    for action in actions {
        match action {
            Action::Pause(time) => thread::sleep(*time),
            // The program does not get the data if the address is not correct. Thus the
            // test fails.
            Action::Write(address, data) => drop(storage.write(*address, data)),
        }
    }
}

/// Changes an error into the reason why the runner cannot do a script.
///
/// - `error`: the error.
fn unsupported(error: impl ToString) -> Unsupported {
    Unsupported(error.to_string())
}

/// Divides the operands of a command into words. Quotation marks keep a word
/// together, and a `#` at the start of a word starts a comment.
///
/// - `text`: the operands.
fn arguments(text: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut rest = text.trim_start();
    while !rest.is_empty() && !rest.starts_with('#') {
        let quoted = rest.strip_prefix('"').and_then(|rest| rest.split_once('"'));
        let (word, next) =
            quoted.or_else(|| rest.split_once(char::is_whitespace)).unwrap_or((rest, ""));
        result.push(word.to_owned());
        rest = next.trim_start();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn divides_operands() {
        assert_eq!(arguments("\"a b/c.core\"  0x0 # text"), ["a b/c.core", "0x0"]);
        assert_eq!(arguments(" svc .1"), ["svc", ".1"]);
        assert!(arguments("# text").is_empty());
    }

    #[test]
    fn replaces_symbols() {
        let mut runner = Runner::new().unwrap();
        runner.command("defsym", "testpath \"/tests\"").unwrap();
        assert_eq!(runner.replace_symbols("a $(testpath)/b $(c) $("), "a /tests/b $(c) $(");
    }
}
