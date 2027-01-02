// SPDX-License-Identifier: QPL-1.0
// HAO.C        (C) Copyright Bernard van der Helm, 2002-2012
//                            (C) Copyright Bernard van der Helm, 2002-2011
// Translated to Rust from hao.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The automatic operator.
//!
//! A rule has a target and a command. The target is a regular expression. If a message agrees
//! with the target, the automatic operator does the command. The usual operator sees all
//! messages too.

use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, PoisonError, RwLock};
use std::{fmt, mem};

use hh_processor::Exit;
use regex::{Captures, Regex};

use crate::event::write_psw;
use crate::{Event, Listener};

/// The largest number of rules.
const MOST_RULES: usize = 64;

/// The reason why a change to the rules is not possible.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RuleError {
    Full,
    /// The target before this one has no command yet.
    NeedsCommand,
    NeedsTarget,
    Empty,
    /// A rule with this number has the same target.
    Duplicate(usize),
    Expression(String),
    /// The command of a rule agrees with the target of a rule. This can cause an endless loop.
    Loop(usize),
    /// The command changes the rules.
    Recursive,
    Missing(usize),
}

impl fmt::Display for RuleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Full => write!(f, "there can be only {MOST_RULES} rules"),
            Self::NeedsCommand => f.write_str("the last target has no command yet"),
            Self::NeedsTarget => f.write_str("give the target before the command"),
            Self::Empty => f.write_str("the target or the command is empty"),
            Self::Duplicate(index) => write!(f, "rule {index} has the same target"),
            Self::Expression(error) => f.write_str(error),
            Self::Loop(index) => write!(f, "this causes an endless loop with rule {index}"),
            Self::Recursive => f.write_str("a rule cannot change the rules"),
            Self::Missing(index) => write!(f, "rule {index} does not exist"),
        }
    }
}

/// The rules, with their numbers.
#[derive(Default)]
struct Rules {
    complete: BTreeMap<usize, Rule>,
    /// The number and the target of a rule that has no command yet.
    target: Option<(usize, Regex)>,
}

/// A complete rule.
struct Rule {
    target: Regex,
    command: String,
}

/// A listener that does commands when it receives messages.
pub(crate) struct AutomaticOperator {
    /// The usual operator.
    listener: Arc<dyn Listener>,
    rules: RwLock<Rules>,
    commands: Sender<String>,
}

impl AutomaticOperator {
    /// Makes an automatic operator without rules. The result also has the queue of the commands
    /// that a different thread must do.
    ///
    /// - `listener`: the usual operator.
    pub(crate) fn new(listener: Arc<dyn Listener>) -> (Self, Receiver<String>) {
        let (commands, queue) = channel();
        (Self { listener, rules: RwLock::default(), commands }, queue)
    }

    /// Adds the target of a new rule, and returns the number of the rule.
    ///
    /// - `target`: the regular expression.
    pub(crate) fn add_target(&self, target: &str) -> Result<usize, RuleError> {
        let mut rules = self.rules.write().unwrap_or_else(PoisonError::into_inner);
        if rules.target.is_some() {
            return Err(RuleError::NeedsCommand);
        }
        if target.is_empty() {
            return Err(RuleError::Empty);
        }
        let complete = &rules.complete;
        if let Some((&index, _)) = complete.iter().find(|(_, rule)| rule.target.as_str() == target)
        {
            return Err(RuleError::Duplicate(index));
        }
        let free = (0..MOST_RULES).find(|index| !complete.contains_key(index));
        let index = free.ok_or(RuleError::Full)?;
        let target =
            Regex::new(target).map_err(|error| RuleError::Expression(error.to_string()))?;
        if let Some((&other, _)) = complete.iter().find(|(_, rule)| target.is_match(&rule.command))
        {
            return Err(RuleError::Loop(other));
        }
        rules.target = Some((index, target));
        Ok(index)
    }

    /// Adds the command of the new rule, and returns the number of the rule.
    ///
    /// - `command`: the command. `$1` is the first group of the target. `$$` is a dollar sign.
    ///   ``$` `` and `$'` are the parts of the message before and after the target.
    pub(crate) fn add_command(&self, command: &str) -> Result<usize, RuleError> {
        let mut rules = self.rules.write().unwrap_or_else(PoisonError::into_inner);
        let Some((index, target)) = &rules.target else { return Err(RuleError::NeedsTarget) };
        let index = *index;
        if command.is_empty() {
            return Err(RuleError::Empty);
        }
        if command.split_whitespace().next().is_some_and(|word| word.eq_ignore_ascii_case("hao")) {
            return Err(RuleError::Recursive);
        }
        let complete = rules.complete.iter().map(|(&other, rule)| (other, &rule.target));
        let mut targets = complete.chain([(index, target)]);
        if let Some((other, _)) = targets.find(|(_, target)| target.is_match(command)) {
            return Err(RuleError::Loop(other));
        }
        drop(targets);
        if let Some((_, target)) = rules.target.take() {
            rules.complete.insert(index, Rule { target, command: command.to_owned() });
        }
        Ok(index)
    }

    /// Removes a rule.
    ///
    /// - `index`: the number of the rule.
    pub(crate) fn remove(&self, index: usize) -> Result<(), RuleError> {
        let mut rules = self.rules.write().unwrap_or_else(PoisonError::into_inner);
        if rules.target.take_if(|(other, _)| *other == index).is_some() {
            return Ok(());
        }
        rules.complete.remove(&index).map(drop).ok_or(RuleError::Missing(index))
    }

    /// Removes all rules.
    pub(crate) fn clear(&self) {
        drop(mem::take(&mut *self.rules.write().unwrap_or_else(PoisonError::into_inner)));
    }

    /// Returns a description of each rule.
    pub(crate) fn list(&self) -> Vec<String> {
        let rules = self.rules.read().unwrap_or_else(PoisonError::into_inner);
        let complete = rules.complete.iter();
        let mut lines: Vec<_> = complete
            .map(|(index, Rule { target, command })| format!("{index:02} {target} -> {command}"))
            .collect();
        if let Some((index, target)) = &rules.target {
            lines.push(format!("{index:02} {target} -> (no command yet)"));
        }
        lines
    }

    /// Finds the rules for a message, and gives their commands to the queue.
    ///
    /// - `message`: one line.
    fn examine(&self, message: &str) {
        let message = message.trim();
        let rules = self.rules.read().unwrap_or_else(PoisonError::into_inner);
        for (index, rule) in &rules.complete {
            if let Some(groups) = rule.target.captures(message) {
                let command = fill(&rule.command, message, &groups);
                let text = format!("rule {index:02} does the command: {command}");
                self.listener.event(Event::Message(text));
                // After the end of the system, commands are not possible.
                let _ = self.commands.send(command);
            }
        }
    }

    /// Returns the usual operator, who sees messages that the rules must not use.
    pub(crate) fn listener(&self) -> &dyn Listener {
        &*self.listener
    }
}

impl Listener for AutomaticOperator {
    fn event(&self, event: Event) {
        let has_rules =
            !self.rules.read().unwrap_or_else(PoisonError::into_inner).complete.is_empty();
        let message = has_rules.then(|| hyperion_text(&event));
        self.listener.event(event);
        if let Some(message) = message {
            message.lines().for_each(|line| self.examine(line));
        }
    }
}

/// Returns the text of an event for the rules. If existing rules use the message number of
/// Hyperion, the text is that of Hyperion.
///
/// - `event`: the event.
fn hyperion_text(event: &Event) -> String {
    match event {
        Event::Asked { device } => format!("HHC00010A Enter input for console {device}"),
        Event::Halted { cpu, reason: Exit::Wait { .. }, psw } => {
            let mut text = format!("HHC00809I Processor CP{cpu:02X}: disabled wait state ");
            // A `String` accepts all text.
            let _ = write_psw(&mut text, psw);
            text
        }
        event => event.to_string(),
    }
}

/// Replaces the variables in the command of a rule.
///
/// - `command`: the command.
/// - `message`: the message.
/// - `groups`: the parts of the message that agree with the target.
fn fill(command: &str, message: &str, groups: &Captures) -> String {
    let whole = groups.get_match();
    let mut result = String::new();
    let mut rest = command;
    while let Some((before, after)) = rest.split_once('$') {
        result.push_str(before);
        let digits = after.bytes().take(2).take_while(u8::is_ascii_digit).count();
        let group = after[..digits].parse().ok().filter(|&number| number > 0);
        let (value, length) = match (after.bytes().next(), group) {
            (Some(b'$'), _) => ("$", 1),
            (Some(b'`'), _) => (&message[..whole.start()], 1),
            (Some(b'\''), _) => (&message[whole.end()..], 1),
            (_, Some(number)) if number < groups.len() => {
                (groups.get(number).map_or("", |group| group.as_str()), digits)
            }
            _ => ("$", 0),
        };
        result.push_str(value);
        rest = &after[length..];
    }
    result + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Makes an automatic operator with rules.
    ///
    /// - `rules`: the targets and the commands.
    fn operator(rules: &[(&str, &str)]) -> (AutomaticOperator, Receiver<String>) {
        let (operator, queue) = AutomaticOperator::new(Arc::new(|_| {}));
        for (index, (target, command)) in rules.iter().enumerate() {
            assert_eq!(operator.add_target(target), Ok(index));
            assert_eq!(operator.add_command(command), Ok(index));
        }
        (operator, queue)
    }

    #[test]
    fn a_rule_uses_parts_of_the_message() {
        let rules = [
            (r"IEF(\d+)([A-Z]) (\w+)", "/c $3 $1$2 $$5 $4 $9 $"),
            ("B", "msg <$`|$'>"),
            ("^HHC00809I.*CP00", "quit"),
            ("HHC00010A", "/"),
        ];
        let (operator, queue) = operator(&rules);
        operator.event(Event::Message("  IEF123I JOB7 X \nABC\nnothing".to_owned()));
        let psw = vec![0, 0x0A, 0, 0, 0, 0, 0, 1];
        let reason = Exit::Wait { interruptible: false };
        operator.event(Event::Halted { cpu: 0, reason, psw });
        operator.event(Event::Asked { device: "009".parse().unwrap() });
        let commands: Vec<_> = queue.try_iter().collect();
        let job = "/c JOB7 123I $5 $4 $9 $";
        assert_eq!(commands, [job, "msg <IEF123I JO|7 X>", "msg <A|C>", "quit", "/"][..]);
    }

    #[test]
    fn incorrect_rules_have_errors() {
        let (operator, _queue) = operator(&[("ONE", "two"), ("THREE", "four")]);
        assert_eq!(operator.add_command("x"), Err(RuleError::NeedsTarget));
        assert_eq!(operator.add_target(""), Err(RuleError::Empty));
        assert_eq!(operator.add_target("THREE"), Err(RuleError::Duplicate(1)));
        assert_eq!(operator.add_target("f.ur"), Err(RuleError::Loop(1)));
        assert!(matches!(operator.add_target("("), Err(RuleError::Expression(_))));
        assert_eq!(operator.remove(0), Ok(()));
        assert_eq!(operator.remove(0), Err(RuleError::Missing(0)));
        assert_eq!(operator.add_target("FIVE"), Ok(0));
        assert_eq!(operator.add_target("SIX"), Err(RuleError::NeedsCommand));
        assert_eq!(operator.add_command("/FIVE"), Err(RuleError::Loop(0)));
        assert_eq!(operator.add_command("HAO clear"), Err(RuleError::Recursive));
        assert_eq!(operator.list(), ["01 THREE -> four", "00 FIVE -> (no command yet)"]);
        operator.clear();
        assert!(operator.list().is_empty());
    }
}
