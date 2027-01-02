// SPDX-License-Identifier: QPL-1.0

//! The work for one client.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use hh_host::acceptor::{Stream, is_temporary};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::control::{Shared, Work};
use crate::methods::{self, METHODS, parameters};
use crate::protocol::{EventData, Failure, Request, VERSION, notification, response};

/// The largest size of a request.
const LONGEST_LINE: usize = 1 << 20;
/// The largest size of the first request.
const LONGEST_FIRST_LINE: usize = 4 << 10;
/// The longest time until the first request.
const GREETING_LIMIT: Duration = Duration::from_secs(10);
/// The longest time until the thread for the events finds that the client went away.
const EVENT_INTERVAL: Duration = Duration::from_millis(500);

/// The side of the connection that sends. Two threads use it.
struct Output {
    stream: Arc<dyn Stream>,
    /// Only one thread writes at the same time. Thus the lines do not mix.
    lock: Mutex<()>,
    is_closed: AtomicBool,
    /// A thread has this lock while it does a request.
    request: Mutex<()>,
}

impl Output {
    /// Sends one or more full lines.
    ///
    /// - `lines`: the lines.
    fn send(&self, lines: &str) -> io::Result<()> {
        let _lock = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        self.stream.write_all(lines.as_bytes())
    }

    /// Closes the connection. If a request is not complete, its response comes first.
    fn close(&self) {
        let _request = self.request.lock().unwrap_or_else(PoisonError::into_inner);
        self.is_closed.store(true, Ordering::Release);
        self.stream.close();
    }
}

/// A client.
pub(crate) struct Client {
    shared: Arc<Shared>,
    output: Arc<Output>,
    /// The client said `hello`.
    is_known: bool,
    /// The client gets the events.
    is_subscribed: bool,
}

/// The function that must follow a response.
type Next = Option<u64>;

impl Client {
    /// Makes a client.
    ///
    /// - `shared`: the data of all clients.
    /// - `stream`: the connection.
    pub fn new(shared: Arc<Shared>, stream: Arc<dyn Stream>) -> Self {
        let output = Output {
            stream,
            lock: Mutex::default(),
            is_closed: AtomicBool::new(false),
            request: Mutex::default(),
        };
        Self { shared, output: Arc::new(output), is_known: false, is_subscribed: false }
    }

    /// Does all requests until the client closes the connection, or the system ends.
    pub fn serve(mut self) {
        // Without this, the connection also works.
        let _ = self.output.stream.make_interactive();
        let begin = Instant::now();
        let mut buffer = Vec::new();
        let mut data = vec![0; 8 << 10];
        loop {
            match self.output.stream.read(&mut data) {
                Ok(0) => break,
                Ok(length) => buffer.extend_from_slice(&data[..length]),
                Err(error) if is_temporary(&error) => {}
                Err(_) => break,
            }
            if !self.accept(&mut buffer) || self.shared.log.has_ended() {
                break;
            }
            let limit = if self.is_known { LONGEST_LINE } else { LONGEST_FIRST_LINE };
            let is_late = !self.is_known && begin.elapsed() > GREETING_LIMIT;
            if buffer.len() > limit || is_late {
                break;
            }
        }
        if self.is_subscribed && self.shared.log.has_ended() {
            // The thread for the events closes the connection after the last event.
            return;
        }
        self.output.close();
    }

    /// Does the requests of all full lines. The result is false if the connection must end.
    ///
    /// - `buffer`: the data. The function removes the lines.
    fn accept(&mut self, buffer: &mut Vec<u8>) -> bool {
        let Some(end) = buffer.iter().rposition(|&byte| byte == b'\n') else { return true };
        let lines: Vec<u8> = buffer.drain(..=end).collect();
        lines.split(|&byte| byte == b'\n').filter(|line| !line.trim_ascii().is_empty()).all(
            |line| {
                let output = Arc::clone(&self.output);
                let _request = output.request.lock().unwrap_or_else(PoisonError::into_inner);
                let _work = self.shared.begin_work();
                self.request(line)
            },
        )
    }

    /// Does one request. The result is false if the connection must end.
    ///
    /// - `line`: the request.
    fn request(&mut self, line: &[u8]) -> bool {
        let (id, result) = match serde_json::from_slice::<Value>(line) {
            // A web page can send an HTTP request to a port of this host. Its first line is not
            // JSON. Thus the connection ends before the page can send a correct request.
            Err(error) => (Some(Value::Null), Err(Failure::new(Failure::NOT_JSON, error))),
            Ok(value) => {
                let id = value.get("id").cloned();
                match serde_json::from_value::<Request>(value) {
                    Ok(request) if request.jsonrpc == "2.0" => {
                        (request.id, self.call(&request.method, request.params))
                    }
                    Ok(_) => {
                        let failure = Failure::new(Failure::NOT_A_REQUEST, "jsonrpc is not 2.0");
                        (Some(id.unwrap_or_default()), Err(failure))
                    }
                    Err(error) => {
                        let failure = Failure::new(Failure::NOT_A_REQUEST, error);
                        (Some(id.unwrap_or_default()), Err(failure))
                    }
                }
            }
        };
        let (result, next) = match result {
            Ok((value, next)) => (Ok(value), next),
            Err(failure) => (Err(failure), None),
        };
        if let Some(id) = id
            && self.output.send(&response(id, result)).is_err()
        {
            return false;
        }
        if let Some(after) = next {
            self.send_events(after);
        }
        // If this is false, the function that reads closes the connection.
        self.is_known
    }

    /// Calls a method. The result also contains the number of an event if the events after it
    /// must follow the response.
    ///
    /// - `method`: the name of the method.
    /// - `params`: its parameters.
    fn call(&mut self, method: &str, params: Value) -> Result<(Value, Next), Failure> {
        if method == "hello" {
            return Ok((self.greet(params)?, None));
        }
        if !self.is_known {
            return Err(Failure::new(Failure::NOT_PERMITTED, "the first method must be hello"));
        }
        if method == "subscribe" {
            return self.subscribe(params);
        }
        let found = METHODS.iter().find(|known| known.name == method).ok_or_else(|| {
            Failure::new(Failure::UNKNOWN_METHOD, format!("there is no method {method:?}"))
        })?;
        Ok(((found.function)(&self.shared.emulator, params)?, None))
    }

    /// Does the method `hello`: examines the token and the version of the client.
    ///
    /// - `params`: the parameters.
    fn greet(&mut self, params: Value) -> methods::Result {
        #[derive(Deserialize)]
        struct Parameters {
            version: u32,
            #[serde(default)]
            token: String,
        }
        let Parameters { version, token } = parameters(params)?;
        if self.shared.token.as_ref().is_some_and(|correct| !is_same(correct, &token)) {
            return Err(Failure::new(Failure::NOT_PERMITTED, "the token is not correct"));
        }
        if version != VERSION {
            let text = format!("this program has version {VERSION} of the protocol");
            return Err(Failure::new(Failure::PARAMETERS, text));
        }
        self.is_known = true;
        Ok(json!({
            "version": VERSION,
            "program": "HyperHyperion",
            "program_version": env!("CARGO_PKG_VERSION"),
            "uptime": self.shared.emulator.uptime().as_secs(),
            "last_event": self.shared.log.last(),
        }))
    }

    /// Does the method `subscribe`: starts to send the events.
    ///
    /// - `params`: the parameters.
    fn subscribe(&mut self, params: Value) -> Result<(Value, Next), Failure> {
        #[derive(Deserialize)]
        struct Parameters {
            after: Option<u64>,
        }
        let Parameters { after } = parameters(params)?;
        if self.is_subscribed {
            return Err(Failure::new(Failure::NOT_DONE, "the events come already"));
        }
        let last = self.shared.log.last();
        let after = after.unwrap_or(last).min(last);
        self.is_subscribed = true;
        Ok((json!({ "after": after }), Some(after)))
    }

    /// Starts the thread that sends the events.
    ///
    /// - `after`: the number of the last event that the client has.
    fn send_events(&mut self, after: u64) {
        let (shared, output) = (Arc::clone(&self.shared), Arc::clone(&self.output));
        let work = self.shared.begin_work();
        let thread = thread::Builder::new().name("control events".to_owned());
        let result = thread.spawn(move || {
            send_events(&shared, &output, after, &work);
            output.close();
        });
        if result.is_err() {
            // The client sees the end of the connection, and can connect again.
            self.is_known = false;
        }
    }
}

/// Sends events until the system ends or the client closes the connection.
///
/// - `shared`: the data of all clients.
/// - `output`: the connection.
/// - `after`: the number of the last event that the client has.
/// - `_work`: tells that the last event is not sent yet.
fn send_events(shared: &Shared, output: &Output, mut after: u64, _work: &Work) {
    while !output.is_closed.load(Ordering::Acquire) {
        // The order is important: after the end, there are no new events.
        let has_ended = shared.log.has_ended();
        let entries = shared.log.after(after, EVENT_INTERVAL);
        let (Some(first), Some(last)) = (entries.first(), entries.last()) else {
            if has_ended {
                return;
            }
            continue;
        };
        let mut lines = String::new();
        // The log does not wait for a slow client. Thus a client can lose events.
        let lost = first.number - after - 1;
        if lost > 0 {
            lines += &notification("lost", json!({ "count": lost }));
        }
        after = last.number;
        lines.extend(entries.iter().map(|entry| notification("event", EventData::from(entry))));
        if output.send(&lines).is_err() {
            return;
        }
    }
}

/// Compares two tokens. The time does not show how many characters are the same.
///
/// - `correct`: the correct token.
/// - `token`: the token of the client.
fn is_same(correct: &str, token: &str) -> bool {
    let differences =
        correct.bytes().zip(token.bytes()).fold(0, |sum, (one, other)| sum | (one ^ other));
    correct.len() == token.len() && differences == 0
}
