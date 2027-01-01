// SPDX-License-Identifier: QPL-1.0
// Translated to Rust from tests/redtest.rexx, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27. The notices in that file are:
//
// This file was put into the public domain 2015-10-05 by John P.
// Hartmann.  You can use it for anything you like, as long as
// this notice remains.
//
// Rewritten & bugs fixed by "Fish" (David B. Trout) Apr-May 2017

//! Examines the results of a test script.

use std::fmt;

use hh_text::operand::{hex_bytes, without_comment};

use crate::Unsupported;

/// A wait-state PSW with this value in its last two bytes tells that the guest
/// program did not complete correctly.
const DEAD: [u8; 2] = [0xDE, 0xAD];

/// A result that is not correct.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// The name of the test case.
    pub testcase: String,
    /// The line number in the script.
    pub line: usize,
    /// What is not correct.
    pub text: String,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}, line {}: {}", self.testcase, self.line, self.text)
    }
}

/// The text in the message of a program that does not do its tests.
const SKIPPED: &str = "Skipping tests";

/// The results of all test cases in one script.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Verdict {
    /// The number of test cases that the script completed.
    pub completed: u32,
    /// The results that are not correct.
    pub failures: Vec<Failure>,
}

/// The state of the current test case.
#[derive(Default)]
struct Testcase {
    name: String,
    /// The CPU stopped after the last command that started it.
    stopped: bool,
    /// The script expects that the CPU does not stop.
    expects_timeout: bool,
    /// The code of the last program interruption.
    program: Option<u16>,
    /// The instruction that caused the last program interruption.
    instruction: Vec<u8>,
    /// The program interruption code that the script expects.
    expected_program: Option<u16>,
    /// The last line of the last storage display: a maximum of 16 bytes.
    storage: Option<Vec<u8>>,
    /// The storage key from the last storage display.
    key: Option<u8>,
    /// The values from the last display of the general registers.
    registers: Option<[u64; 16]>,
    /// The values from the last display of the control registers.
    control_registers: Option<[u64; 16]>,
    /// Messages for the next failure.
    explanations: Vec<String>,
}

/// One `*If` block.
struct Condition {
    /// The orders in the block apply.
    active: bool,
    /// The orders around the block apply.
    outer: bool,
}

/// Receives the results of commands, and the orders that tell which results are
/// correct.
#[derive(Default)]
pub struct Judge {
    line: usize,
    test: Testcase,
    conditions: Vec<Condition>,
    verdict: Verdict,
}

impl Judge {
    /// Sets the line number for the next failures.
    ///
    /// - `line`: the line number in the script.
    pub fn set_line(&mut self, line: usize) {
        self.line = line;
    }

    /// Returns the verdict. Use it after the last line of the script.
    pub fn finish(self) -> Verdict {
        self.verdict
    }

    /// Records the result of a storage display.
    ///
    /// - `last_line`: the bytes in the last line of the display.
    /// - `key`: the storage key.
    pub fn storage(&mut self, last_line: Vec<u8>, key: u8) {
        self.test.storage = Some(last_line);
        self.test.key = Some(key);
    }

    /// Records the values of the general registers.
    ///
    /// - `values`: the 16 registers.
    pub fn registers(&mut self, values: [u64; 16]) {
        self.test.registers = Some(values);
    }

    /// Records the values of the control registers.
    ///
    /// - `values`: the 16 registers.
    pub fn control_registers(&mut self, values: [u64; 16]) {
        self.test.control_registers = Some(values);
    }

    /// Records a program interruption.
    ///
    /// - `code`: the interruption code.
    /// - `instruction`: the instruction that caused it, if it is known.
    pub fn program_interruption(&mut self, code: u16, instruction: Vec<u8>) {
        self.test.program = Some(code);
        self.test.instruction = instruction;
    }

    /// Records that the CPU entered a wait state that no interruption can end.
    /// Examines the PSW: the address must be zero. It can also be `DEAD` if the
    /// script expects the last program interruption.
    ///
    /// - `psw`: the PSW in storage format.
    pub fn wait_state(&mut self, psw: &[u8]) {
        self.test.stopped = true;
        let Testcase { program, expected_program, .. } = self.test;
        let expected = program.is_some() && program == expected_program;
        let correct = psw.ends_with(&[0; 3]) || psw.ends_with(&DEAD) && expected;
        self.check(correct, || {
            let program =
                program.map_or(String::new(), |c| format!(" after program interruption {c:04X}"));
            format!("the program stopped with the PSW {}{program}", hex(psw))
        });
    }

    /// Records that the CPU stopped in a loop of program interruptions.
    pub fn program_loop(&mut self) {
        self.test.stopped = true;
    }

    /// Records that the CPU did not stop in the permitted time.
    pub fn timeout(&mut self) {
        self.check(self.test.expects_timeout, || "the program did not stop in time".to_owned());
    }

    /// Does one order from the script.
    ///
    /// - `name`: the order, such as `*Want`.
    /// - `rest`: the remainder of the line.
    pub fn order(&mut self, name: &str, rest: &str) -> Result<(), Unsupported> {
        // The blocks control all other orders. Thus do them first.
        match name {
            "*If" => {
                let outer = self.active();
                let active = outer && evaluate(rest)?;
                self.conditions.push(Condition { active, outer });
                return Ok(());
            }
            "*Else" => {
                if let Some(condition) = self.conditions.last_mut() {
                    condition.active = condition.outer && !condition.active;
                }
                return Ok(());
            }
            "*Fi" => {
                self.conditions.pop();
                return Ok(());
            }
            _ if !self.active() => return Ok(()),
            _ => (),
        }
        let value = without_comment(rest);
        match name {
            "*Testcase" => self.test = Testcase { name: value.to_owned(), ..Testcase::default() },
            "*Want" => self.want_storage(rest),
            "*Gpr" => self.want_register(value, self.test.registers),
            "*Cr" => self.want_register(value, self.test.control_registers),
            "*Key" => self.want_key(value),
            "*Program" => self.test.expected_program = u16::from_str_radix(value, 16).ok(),
            "*Timeout" => self.test.expects_timeout = true,
            "*Explain" => self.test.explanations.push(rest.to_owned()),
            "*Done" => self.done(value == "nowait"),
            "*Compare" | "*Message" => (),
            _ => return Err(Unsupported(format!("the order {name}"))),
        }
        Ok(())
    }

    /// Receives the commands that the guest program used. The next failure shows them. It is
    /// a failure if the program did not do its tests because a facility is missing.
    ///
    /// - `commands`: the commands.
    pub fn commands(&mut self, commands: Vec<String>) {
        let has_skipped = commands.iter().any(|command| command.contains(SKIPPED));
        self.test.explanations.extend(commands);
        if has_skipped {
            self.check(false, || "the program did not do its tests".to_owned());
        }
    }

    /// Returns true if orders apply at this time.
    fn active(&self) -> bool {
        self.conditions.last().is_none_or(|condition| condition.active)
    }

    /// Compares storage with `*Want "description" digits`.
    ///
    /// - `rest`: the operands of the order.
    fn want_storage(&mut self, rest: &str) {
        let (description, digits) =
            match rest.trim().strip_prefix('"').and_then(|r| r.split_once('"')) {
                Some((description, digits)) => (description, digits),
                None => ("storage", rest),
            };
        self.compare(description, hex_bytes(without_comment(digits)), self.test.storage.clone());
    }

    /// Compares a register with `*Gpr number digits` or `*Cr number digits`.
    ///
    /// - `value`: the operands of the order.
    /// - `registers`: the registers from the last display.
    fn want_register(&mut self, value: &str, registers: Option<[u64; 16]>) {
        let (number, digits) = value.split_once(' ').unwrap_or((value, ""));
        let wanted = u64::from_str_radix(digits.trim(), 16).ok();
        let register = number.parse::<usize>().ok().filter(|&number| number < 16);
        let actual = register.and_then(|number| Some(registers?[number]));
        let bytes = |value: u64| value.to_be_bytes().to_vec();
        self.compare(&format!("register {number}"), wanted.map(bytes), actual.map(bytes));
    }

    /// Compares the storage key with `*Key digits`.
    ///
    /// - `value`: the operand of the order.
    fn want_key(&mut self, value: &str) {
        self.compare("storage key", hex_bytes(value), self.test.key.map(|key| vec![key]));
    }

    /// Compares two values. It is a failure if one of them does not exist.
    ///
    /// - `description`: what the values are.
    /// - `wanted`: the value in the script.
    /// - `actual`: the value from the machine.
    fn compare(&mut self, description: &str, wanted: Option<Vec<u8>>, actual: Option<Vec<u8>>) {
        let text = |value: &Option<Vec<u8>>| value.as_deref().map_or("no value".to_owned(), hex);
        self.check(wanted.is_some() && wanted == actual, || {
            format!("{description}: want {}, got {}", text(&wanted), text(&actual))
        });
    }

    /// Completes a test case.
    ///
    /// - `no_wait`: the test case does not start the CPU.
    fn done(&mut self, no_wait: bool) {
        let Testcase { program, expected_program, stopped, .. } = self.test;
        let instruction = hex(&self.test.instruction);
        self.check(program == expected_program, || {
            let text = |code: Option<u16>| code.map_or("none".to_owned(), |c| format!("{c:04X}"));
            let (want, got) = (text(expected_program), text(program));
            format!("program interruption: want {want}, got {got} (instruction {instruction})")
        });
        self.check(stopped || no_wait, || "the program did not enter a wait state".to_owned());
        self.verdict.completed += 1;
    }

    /// Records a failure if a condition is false. The explanations apply only to
    /// the next check.
    ///
    /// - `correct`: the condition.
    /// - `text`: makes the description of the failure.
    fn check(&mut self, correct: bool, text: impl FnOnce() -> String) {
        if !correct && self.active() {
            let mut text = text();
            for explanation in &self.test.explanations {
                text.push_str("; ");
                text.push_str(explanation);
            }
            let testcase = self.test.name.clone();
            self.verdict.failures.push(Failure { testcase, line: self.line, text });
        }
        self.test.explanations.clear();
    }
}

/// Writes bytes as hexadecimal digits, in groups of four bytes.
///
/// - `bytes`: the bytes.
fn hex(bytes: &[u8]) -> String {
    let group = |group: &[u8]| group.iter().map(|byte| format!("{byte:02X}")).collect::<String>();
    bytes.chunks(4).map(group).collect::<Vec<_>>().join(" ")
}

/// Calculates the condition of an `*If` order: a number, a variable, or a
/// comparison of two of them.
///
/// - `expression`: the condition.
fn evaluate(expression: &str) -> Result<bool, Unsupported> {
    let unsupported = || Unsupported(format!("the condition {expression}"));
    let value = |text: &str| match text {
        "$ptrsize" => Ok(8),
        "$can_s370_mode" | "$can_esa390_mode" | "$can_zarch_mode" => Ok(1),
        number => number.parse::<i64>().map_err(|_| unsupported()),
    };
    match without_comment(expression).split_whitespace().collect::<Vec<_>>()[..] {
        [single] => Ok(value(single)? != 0),
        [left, "=", right] => Ok(value(left)? == value(right)?),
        [left, "\\=", right] => Ok(value(left)? != value(right)?),
        _ => Err(unsupported()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gives orders to a judge, and returns the number of failures.
    ///
    /// - `judge`: the judge, which can already have results.
    /// - `orders`: the lines of the script.
    fn failures(mut judge: Judge, orders: &[&str]) -> usize {
        for order in orders {
            let (name, rest) = order.split_once(' ').unwrap_or((order, ""));
            judge.order(name, rest).unwrap();
        }
        judge.finish().failures.len()
    }

    #[test]
    fn a_dead_wait_state_is_correct_only_after_the_expected_interruption() {
        let run = |expected: &str, actual: Option<u16>| {
            let mut judge = Judge::default();
            judge.order("*Program", expected).unwrap();
            if let Some(code) = actual {
                judge.program_interruption(code, Vec::new());
            }
            judge.wait_state(&[0, 2, 0, 0, 0, 0, 0xDE, 0xAD]);
            failures(judge, &["*Done"])
        };
        assert_eq!(run("7", Some(7)), 0);
        // The wait state and the interruption code are not correct.
        assert_eq!(run("7", Some(1)), 2);
        assert_eq!(run("7", None), 2);
    }

    #[test]
    fn compares_storage_keys_and_registers() {
        let judge = || {
            let mut judge = Judge::default();
            judge.storage(vec![1, 2, 3, 4, 5], 0x06);
            judge.registers([0x42; 16]);
            judge
        };
        assert_eq!(failures(judge(), &["*Want 01020304 05 # text", "*Key 06", "*Gpr 2 0042"]), 0);
        assert_eq!(failures(judge(), &["*Want \"sum\" 01020304 06", "*Key 00", "*Gpr 2 1"]), 3);
        assert_eq!(failures(judge(), &["*Want", "*Gpr 16 42"]), 2);
        assert_eq!(failures(Judge::default(), &["*Want 00", "*Key 00", "*Gpr 2 0"]), 3);
    }

    #[test]
    fn a_testcase_must_enter_a_wait_state() {
        assert_eq!(failures(Judge::default(), &["*Done"]), 1);
        assert_eq!(failures(Judge::default(), &["*Done nowait"]), 0);
        let mut judge = Judge::default();
        judge.timeout();
        assert_eq!(failures(judge, &["*Done"]), 2);
    }

    #[test]
    fn conditions_control_the_orders_in_their_block() {
        let fail = "*Want 00";
        assert_eq!(failures(Judge::default(), &["*If 0", fail, "*Else", fail, "*Fi"]), 1);
        assert_eq!(failures(Judge::default(), &["*If $ptrsize = 4", fail, "*Fi", fail]), 1);
        // The `*Else` of an inner block does not apply in an inactive block.
        let nested = ["*If 0", "*If 1", fail, "*Else", fail, "*Fi", "*Fi"];
        assert_eq!(failures(Judge::default(), &nested), 0);
    }
}
