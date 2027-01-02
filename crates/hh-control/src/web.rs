// SPDX-License-Identifier: QPL-1.0
// HTTPSERV.C   (C) Copyright Jan Jaeger, 2002-2012
//              (C) Copyright TurboHercules, SAS 2010-2011
// Translated to Rust from httpserv.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The web server of the emulator.
//!
//! It gives the state of the machine to a browser or to a different program, and does operator
//! commands. The command `http` controls it.
//!
//! - `request` reads a request and makes a response.
//! - `pages` contains the pages with the state of the machine.
//! - `files` reads the files of the user.

mod files;
mod pages;
mod request;

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use hh_host::acceptor::{Acceptor, Stream};
use hh_system::{CommandInfo, Emulator, Extension};

use crate::EventLog;
use crate::control::{MAX_CLIENTS, is_same};
use pages::Rates;
use request::{Request, Response, base64};

/// The delay after an incorrect password. It makes a search for the password slow.
const WRONG_PASSWORD_DELAY: Duration = Duration::from_secs(1);

/// The commands of the server.
const COMMANDS: &[CommandInfo] = &[
    CommandInfo {
        names: &["http"],
        usage: "[START | STOP | PORT number [NOAUTH | AUTH user password] | ROOT directory]",
        summary: "Controls the web server, or shows its state.",
    },
    CommandInfo {
        names: &["httpport"],
        usage: "number [NOAUTH | AUTH user password]",
        summary: "Sets the port of the web server, and starts it.",
    },
    CommandInfo {
        names: &["httproot"],
        usage: "directory",
        summary: "Sets the directory with the files of the web server.",
    },
];

/// The properties of the server that the operator can change.
#[derive(Default)]
struct State {
    port: Option<u16>,
    /// The correct value of the authorization, if the server needs a password.
    authorization: Option<String>,
    user: String,
    /// The absolute name of the directory with the files.
    root: Option<PathBuf>,
    acceptor: Option<Acceptor>,
}

/// The web server. It is an [`Extension`], because the operator controls it with commands.
pub struct WebServer {
    log: Arc<EventLog>,
    state: Mutex<State>,
}

/// The data for all requests.
struct Site {
    emulator: Emulator,
    log: Arc<EventLog>,
    authorization: Option<String>,
    root: Option<PathBuf>,
    rates: Mutex<Rates>,
    clients: AtomicUsize,
}

impl WebServer {
    /// Makes a server that does not operate yet.
    ///
    /// - `log`: receives the events of the system.
    pub fn new(log: Arc<EventLog>) -> Self {
        Self { log, state: Mutex::default() }
    }

    /// Returns the port while the server operates.
    pub fn port(&self) -> Option<u16> {
        self.lock().acceptor.as_ref()?.port()
    }

    /// Locks the properties.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts the server.
    ///
    /// - `emulator`: the system.
    fn start(&self, emulator: &Emulator) -> Result<Vec<String>, String> {
        let mut state = self.lock();
        if state.acceptor.is_some() {
            return Err("the web server operates already".to_owned());
        }
        let port = state.port.ok_or("use http port to set the port first")?;
        let site = Arc::new(Site {
            emulator: emulator.clone(),
            log: Arc::clone(&self.log),
            authorization: state.authorization.clone(),
            root: state.root.clone(),
            rates: Mutex::new(Rates::new(emulator)),
            clients: AtomicUsize::new(0),
        });
        // Without a password, only the users of this computer can connect.
        let host = if site.authorization.is_some() { "0.0.0.0" } else { "127.0.0.1" };
        let acceptor = Acceptor::bind(&format!("{host}:{port}"), move |stream| {
            accept(&site, &stream);
        });
        let acceptor = acceptor.map_err(|error| format!("the web server cannot start: {error}"))?;
        let port = acceptor.port().unwrap_or(port);
        state.acceptor = Some(acceptor);
        Ok(vec![format!("the web server has the address http://{host}:{port}/")])
    }

    /// Stops the server.
    fn stop(&self) -> Result<Vec<String>, String> {
        // The thread of the server does not use the lock. Thus it can end.
        match self.lock().acceptor.take() {
            Some(_) => Ok(vec!["the web server stopped".to_owned()]),
            None => Err("the web server does not operate".to_owned()),
        }
    }

    /// Describes the server.
    fn describe(&self) -> Vec<String> {
        let state = self.lock();
        let operates = if state.acceptor.is_some() { "operates" } else { "does not operate" };
        let port = state.port.map_or("-".to_owned(), |port| port.to_string());
        let password = if state.authorization.is_some() {
            format!("user {}", state.user)
        } else {
            "no password".to_owned()
        };
        let root = state.root.as_ref().map_or("-".into(), |root| root.display().to_string());
        vec![
            format!("the web server {operates}"),
            format!("port {port}, {password}"),
            format!("directory {root}"),
        ]
    }

    /// Sets the port and the password.
    ///
    /// - `port`: the number of the port. With zero, the host selects a port.
    /// - `access`: the words after the port.
    fn set_port(&self, port: &str, access: &[&str]) -> Result<(), String> {
        let mut state = self.lock();
        if state.acceptor.is_some() {
            return Err("stop the web server first".to_owned());
        }
        let port = port.parse().map_err(|_| format!("{port} is not a port number"))?;
        let is = |word: &str, name: &str| word.eq_ignore_ascii_case(name);
        (state.user, state.authorization) = match *access {
            [] => Default::default(),
            [word] if is(word, "noauth") => Default::default(),
            // A colon is the end of the name in a request.
            [word, user, password]
                if is(word, "auth") && !user.contains(':') && !password.is_empty() =>
            {
                let value = base64(format!("{user}:{password}").as_bytes());
                (user.to_owned(), Some(value))
            }
            _ => return Err("use NOAUTH, or AUTH with a user and a password".to_owned()),
        };
        state.port = Some(port);
        Ok(())
    }

    /// Sets the directory with the files. The change is for the next start of the server.
    ///
    /// - `directory`: the name of the directory.
    fn set_root(&self, directory: &str) -> Result<(), String> {
        let describe = |error| format!("{directory}: {error}");
        let root = std::fs::canonicalize(directory).map_err(describe)?;
        if !root.is_dir() {
            return Err(format!("{directory} is not a directory"));
        }
        self.lock().root = Some(root);
        Ok(())
    }
}

impl Extension for WebServer {
    fn commands(&self) -> &'static [CommandInfo] {
        COMMANDS
    }

    fn run(
        &self,
        emulator: &Emulator,
        name: &str,
        arguments: &[&str],
    ) -> Result<Vec<String>, String> {
        let words: Vec<String> = arguments.iter().map(|word| word.to_ascii_lowercase()).collect();
        let first = words.first().map(String::as_str);
        match (name, first, arguments) {
            ("http", None, _) => Ok(self.describe()),
            ("http", Some("start"), [_]) => self.start(emulator),
            ("http", Some("stop"), [_]) => self.stop(),
            ("http", Some("port"), [_, port, access @ ..]) => {
                self.set_port(port, access).map(|()| Vec::new())
            }
            ("httpport", _, [port, access @ ..]) => {
                self.set_port(port, access)?;
                self.start(emulator)
            }
            ("http", Some("root"), [_, directory]) | ("httproot", _, [directory]) => {
                self.set_root(directory).map(|()| Vec::new())
            }
            _ => {
                let usage = COMMANDS.iter().find(|info| info.names.contains(&name));
                let usage = usage.map_or("", |info| info.usage);
                Err(format!("use the command like this: {name} {usage}"))
            }
        }
    }
}

/// Starts the thread for a client. If there are too many clients, the function closes the
/// connection.
///
/// - `site`: the data for all requests.
/// - `stream`: the connection.
fn accept(site: &Arc<Site>, stream: &Arc<dyn Stream>) {
    if site.clients.fetch_add(1, Ordering::AcqRel) < MAX_CLIENTS {
        let (site, stream) = (Arc::clone(site), Arc::clone(stream));
        let thread = thread::Builder::new().name("web".to_owned()).spawn(move || {
            if let Some(response) = Request::read(&*stream).map(|request| match request {
                Ok(request) => site.answer(&request),
                Err(response) => response,
            }) {
                // If the client went away, it does not need the response.
                let _ = response.send(&*stream);
            }
            stream.close();
            site.clients.fetch_sub(1, Ordering::AcqRel);
        });
        if thread.is_ok() {
            return;
        }
    }
    site.clients.fetch_sub(1, Ordering::AcqRel);
    stream.close();
}

impl Site {
    /// Makes the response to a request.
    ///
    /// - `request`: the request.
    fn answer(&self, request: &Request) -> Response {
        match &self.authorization {
            Some(correct) if !request.password().is_some_and(|value| is_same(correct, value)) => {
                if request.password().is_some() {
                    thread::sleep(WRONG_PASSWORD_DELAY);
                }
                return Response::error(401, "This server needs a user and a password")
                    .with_header("WWW-Authenticate: Basic realm=\"HyperHyperion\"");
            }
            // A different site can give its name the address of this computer. Then its pages
            // could read the state of the machine.
            None if !request.is_for_this_computer() => {
                return Response::error(403, "Use the name localhost for this server");
            }
            _ => {}
        }
        match request.path.strip_prefix("/cgi-bin/") {
            Some(_) if request.is_from_other_site() => {
                Response::error(403, "A page of a different site cannot use this server")
            }
            Some(name) => pages::answer(self, name.trim_matches('/'), request),
            None => files::answer(self.root.as_deref(), request),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_document_contains_all_commands() {
        let document = include_str!("../../../docs/WEB.md");
        for command in COMMANDS {
            assert!(document.contains(&format!("\n| `{} ", command.names[0])), "{command:?}");
        }
    }
}
