// SPDX-License-Identifier: QPL-1.0

//! A running machine and its operator.
//!
//! All news comes to one thread through a queue: the keys, the responses and the events of the
//! machine. Only this thread writes on the screen. A second thread does the commands. Thus the
//! operator sees the messages while a long command runs.

use std::error::Error;
use std::io::{self, BufRead, IsTerminal, stdin, stdout};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use crossterm::event::{self, Event as Input, KeyEvent, KeyEventKind};
use hh_system::config::{MachineConfig, Step};
use hh_system::{Emulator, Event, Reply, Symbols};
use jiff::ZonedDateTime;

use crate::arguments::Arguments;
use crate::editor::{Editor, Effect};
use crate::screen::{Plain, Screen, Style, Terminal};

/// Something that the operator sees or does.
enum News {
    /// An event of the machine.
    Machine(Event),
    /// The response to a command.
    Reply(Reply),
    /// The operator pressed a key.
    Key(KeyEvent),
    /// The operator put a text from a different window into the line.
    Paste(String),
    /// The size of the terminal is different.
    Resize,
    /// A full line arrived from an input that is not a terminal.
    Line(String),
    /// The host wants the program to end.
    End,
}

/// Runs a machine until it ends.
///
/// - `arguments`: the arguments of the program.
pub fn run(arguments: &Arguments) -> Result<(), Box<dyn Error>> {
    let symbols = Arc::new(Symbols::new());
    for (name, value) in &arguments.symbols {
        symbols.define(name, value);
    }
    let (config, notes) = MachineConfig::load(&arguments.config()?, &symbols)?;

    let (sender, news) = channel();
    let events = sender.clone();
    // If the other end of the queue does not exist, the program ends.
    let listener = move |event| drop(events.send(News::Machine(event)));
    let emulator = Emulator::new(&config, symbols, Arc::new(listener))?;
    let end = sender.clone();
    ctrlc::set_handler(move || drop(end.send(News::End)))?;

    let uses_terminal = !arguments.plain && stdin().is_terminal() && stdout().is_terminal();
    let screen: Box<dyn Screen> =
        if uses_terminal { Box::new(Terminal::new()?) } else { Box::new(Plain) };
    let commands = start_commands(&emulator, config.steps, arguments.script(), sender.clone())?;
    let read = if uses_terminal { read_keys } else { read_lines };
    thread::Builder::new().name("input".to_owned()).spawn(move || read(&sender))?;

    let mut session = Session { emulator, commands, screen, editor: Editor::default() };
    let title = format!("HyperHyperion {}", env!("CARGO_PKG_VERSION"));
    let first = [title].into_iter().chain(notes.iter().map(ToString::to_string));
    let result = session.serve(first, &news);
    // If the terminal does not exist anymore, the devices must also write their last changes.
    session.emulator.end();
    Ok(result?)
}

/// Starts the thread that does the commands. First it does the steps of the configuration and the
/// commands of the script.
///
/// - `emulator`: the machine.
/// - `steps`: the steps of the configuration.
/// - `script`: the name of the script.
/// - `news`: receives the responses.
fn start_commands(
    emulator: &Emulator,
    steps: Vec<Step>,
    script: Option<PathBuf>,
    news: Sender<News>,
) -> io::Result<Sender<String>> {
    let (sender, commands) = channel::<String>();
    let emulator = emulator.clone();
    thread::Builder::new().name("commands".to_owned()).spawn(move || {
        emulator.run_steps(&steps);
        let script = script.map(|path| format!("script \"{}\"", path.display()));
        for command in script.into_iter().chain(commands) {
            if news.send(News::Reply(emulator.command(&command))).is_err() {
                return;
            }
        }
    })?;
    Ok(sender)
}

/// Reads the keys of the terminal until an error occurs.
///
/// - `news`: receives the keys.
fn read_keys(news: &Sender<News>) {
    while let Ok(input) = event::read() {
        let result = match input {
            Input::Key(key) if key.kind != KeyEventKind::Release => news.send(News::Key(key)),
            Input::Paste(text) => news.send(News::Paste(text)),
            Input::Resize(..) => news.send(News::Resize),
            _ => Ok(()),
        };
        if result.is_err() {
            return;
        }
    }
}

/// Reads lines until the end of the input. The machine then continues without an operator.
///
/// - `news`: receives the lines.
fn read_lines(news: &Sender<News>) {
    for line in stdin().lock().lines().map_while(Result::ok) {
        if news.send(News::Line(line)).is_err() {
            return;
        }
    }
}

/// The connection between the machine and its operator.
struct Session {
    emulator: Emulator,
    commands: Sender<String>,
    screen: Box<dyn Screen>,
    editor: Editor,
}

impl Session {
    /// Does the work for all news until the machine ends.
    ///
    /// - `first`: the first messages.
    /// - `news`: the queue.
    fn serve(
        &mut self,
        mut first: impl Iterator<Item = String>,
        news: &Receiver<News>,
    ) -> io::Result<()> {
        first.try_for_each(|text| self.show(Style::Message, &text))?;
        self.screen.show_line(&self.editor)?;
        while let Ok(first) = news.recv() {
            // If many messages wait, the line of the operator is necessary only after the last.
            for item in [first].into_iter().chain(news.try_iter()) {
                if matches!(item, News::Machine(Event::Ended)) {
                    return self.show(Style::Message, "The system ended.");
                }
                self.accept(item)?;
            }
            self.screen.show_line(&self.editor)?;
        }
        Ok(())
    }

    /// Does the work for one item.
    ///
    /// - `news`: the item.
    fn accept(&mut self, news: News) -> io::Result<()> {
        match news {
            News::Machine(event) => self.show_event(&event),
            News::Reply(Ok(lines)) if lines.is_empty() => Ok(()),
            News::Reply(Ok(lines)) => self.show(Style::Message, &lines.join("\n")),
            News::Reply(Err(error)) => self.show(Style::Error, &error.to_string()),
            News::Key(key) => match self.editor.press(key) {
                Effect::Changed => Ok(()),
                Effect::Entered(line) => self.submit(line),
                Effect::Leave => self.show(Style::Message, "Type quit to end the system."),
            },
            News::Paste(text) => {
                self.editor.paste(&text);
                Ok(())
            }
            News::Resize => Ok(()),
            News::Line(line) => self.submit(line),
            News::End => {
                // The thread for the commands can be busy.
                let emulator = self.emulator.clone();
                thread::Builder::new().name("end".to_owned()).spawn(move || emulator.end())?;
                Ok(())
            }
        }
    }

    /// Shows a command, and gives it to the thread that does the commands.
    ///
    /// - `line`: the command.
    fn submit(&mut self, line: String) -> io::Result<()> {
        if line.trim().is_empty() {
            return Ok(());
        }
        self.show(Style::Message, &format!("> {line}"))?;
        // The thread exists until the program ends.
        let _ = self.commands.send(line);
        Ok(())
    }

    /// Shows an event of the machine.
    ///
    /// - `event`: the event.
    fn show_event(&mut self, event: &Event) -> io::Result<()> {
        let style = match event {
            Event::Error(_) | Event::Halted { .. } => Style::Error,
            Event::Printed { .. } | Event::System(_) => Style::Console,
            _ => Style::Message,
        };
        let mut text = event.to_string();
        if let Event::Asked { device } = event
            && let Some(prefix) = self.emulator.console_prefix(*device)
        {
            text += &format!(". Start the line with {prefix}");
        }
        self.show(style, &text)
    }

    /// Shows a message with the time.
    ///
    /// - `style`: the type of the message.
    /// - `text`: the message.
    fn show(&mut self, style: Style, text: &str) -> io::Result<()> {
        let time = ZonedDateTime::now().strftime("%H:%M:%S ").to_string();
        let lines: Vec<_> = text.split('\n').map(|line| format!("{time}{line}")).collect();
        self.screen.show(style, &lines.join("\n"))
    }
}
