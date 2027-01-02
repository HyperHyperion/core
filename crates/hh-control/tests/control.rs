// SPDX-License-Identifier: QPL-1.0

//! Tests of the control interface with clients on a TCP port.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

use hh_control::{Control, EventLog, OpenError};
use hh_system::config::MachineConfig;
use hh_system::{Emulator, Event, Listener, Symbols};
use serde_json::{Value, json};

/// The token of the clients.
const TOKEN: &str = "0123456789abcdef";

/// A system with a control interface.
struct Bench {
    control: Option<Control>,
    log: Arc<EventLog>,
    emulator: Emulator,
}

impl Bench {
    /// Starts a system with two CPUs and a console.
    fn new() -> Self {
        let log = Arc::new(EventLog::new(None));
        let mut config = MachineConfig::default();
        for (name, value) in [("archlvl", "z/Arch"), ("numcpu", "2"), ("mainsize", "1")] {
            config.set(name, &[value]).unwrap().unwrap();
        }
        let emulator = Emulator::new(&config, Arc::new(Symbols::new()), log.clone()).unwrap();
        emulator.command("attach 0009 3215-C").unwrap();
        let control = Control::open(emulator.clone(), log.clone(), "0", Some(TOKEN.to_owned()));
        Self { control: Some(control.unwrap()), log, emulator }
    }

    /// Connects a client.
    fn connect(&self) -> Client {
        let port = self.control.as_ref().unwrap().port().unwrap();
        let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        Client { input: BufReader::new(stream.try_clone().unwrap()), output: stream }
    }

    /// Connects a client that said `hello`.
    fn client(&self) -> Client {
        let mut client = self.connect();
        let greeting = client.call("hello", json!({ "version": 1, "token": TOKEN }));
        assert_eq!(greeting["result"]["version"], 1, "{greeting}");
        client
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        self.emulator.end();
    }
}

/// A client.
struct Client {
    input: BufReader<TcpStream>,
    output: TcpStream,
}

impl Client {
    /// Sends a line.
    ///
    /// - `line`: the line, without its end.
    fn send(&mut self, line: &str) {
        self.output.write_all(format!("{line}\n").as_bytes()).unwrap();
    }

    /// Reads the next line. The result is `None` after the end of the connection.
    fn read(&mut self) -> Option<Value> {
        let mut line = String::new();
        // The end of the connection can also be an error, if the client sent more data.
        match self.input.read_line(&mut line) {
            Ok(0) | Err(_) => None,
            Ok(_) => Some(serde_json::from_str(&line).unwrap()),
        }
    }

    /// Calls a method, and returns the response.
    ///
    /// - `method`: the name.
    /// - `params`: the parameters.
    fn call(&mut self, method: &str, params: Value) -> Value {
        let request = json!({ "jsonrpc": "2.0", "id": 7, "method": method, "params": params });
        self.send(&request.to_string());
        let response = self.read().unwrap();
        assert_eq!((&response["jsonrpc"], &response["id"]), (&json!("2.0"), &json!(7)));
        response
    }

    /// Calls a method that must be successful, and returns its result.
    ///
    /// - `method`, `params`: see [`Client::call`].
    fn get(&mut self, method: &str, params: Value) -> Value {
        let mut response = self.call(method, params);
        assert!(response.get("error").is_none(), "{response}");
        response["result"].take()
    }

    /// Calls a method that must fail, and returns the number of the error.
    ///
    /// - `method`, `params`: see [`Client::call`].
    fn fail(&mut self, method: &str, params: Value) -> i64 {
        self.call(method, params)["error"]["code"].as_i64().unwrap()
    }
}

#[test]
fn a_client_controls_the_machine() {
    let bench = Bench::new();
    let mut client = bench.client();
    let lines = client.get("command", json!({ "line": "archlvl" }));
    assert_eq!(lines, json!(["ARCHLVL z/Arch"]));
    assert_eq!(client.fail("command", json!({ "line": "nonsense" })), 1);
    assert_eq!(client.fail("command", json!({ "text": "psw" })), -32602);
    assert_eq!(client.fail("nonsense", Value::Null), -32601);

    bench.emulator.command("gpr 3=1234").unwrap();
    let cpus = client.get("cpus", Value::Null);
    assert_eq!(cpus[1]["cpu"], 1);
    assert_eq!((&cpus[0]["started"], &cpus[0]["instructions"]), (&json!(false), &json!(0)));
    let registers = client.get("registers", json!({ "cpu": 0 }));
    assert_eq!(registers["general"][3], "0000000000001234");
    assert_eq!(registers["access"].as_array().unwrap().len(), 16);
    assert_eq!(client.fail("registers", json!({ "cpu": 2 })), 1);

    let devices = client.get("devices", Value::Null);
    assert_eq!((&devices[0]["device"], &devices[0]["console"]), (&json!("0:0009"), &json!(true)));
    assert_eq!(client.get("properties", Value::Null)["machine"]["cpus"], 2);
    let commands = client.get("commands", Value::Null);
    assert!(commands.as_array().unwrap().iter().any(|one| one["names"][0] == "ipl"));

    assert_eq!(client.get("type", json!({ "device": "9", "text": "hello" })), Value::Null);
    assert_eq!(client.fail("type", json!({ "device": "8", "text": "" })), -32602);
    assert_eq!(client.fail("send", json!({ "text": "d a,l" })), 1);
}

#[test]
fn a_client_gets_the_events() {
    let bench = Bench::new();
    bench.log.event(Event::Message("first".to_owned()));
    let mut client = bench.client();
    assert_eq!(client.get("subscribe", json!({ "after": 0 })), json!({ "after": 0 }));
    let mut event = client.read().unwrap();
    while event["params"]["text"] != "first" {
        event = client.read().unwrap();
    }
    assert_eq!((&event["method"], &event["params"]["type"]), (&json!("event"), &json!("message")));
    let number = event["params"]["number"].as_u64().unwrap();
    bench.log.event(Event::Error("second".to_owned()));
    let event = client.read().unwrap();
    assert_eq!(event["params"]["number"], number + 1);
    assert_eq!(event["params"]["type"], "error");
    assert_eq!(client.fail("subscribe", Value::Null), 1);

    // A different client starts with the next event.
    let mut other = bench.client();
    assert_eq!(other.get("subscribe", Value::Null), json!({ "after": number + 1 }));
    bench.log.event(Event::System("third".to_owned()));
    assert_eq!(other.read().unwrap()["params"]["text"], "third");
}

#[test]
fn a_client_gets_the_last_event_and_the_last_response() {
    let mut bench = Bench::new();
    let mut client = bench.client();
    let mut other = bench.client();
    client.get("subscribe", Value::Null);
    client.send(r#"{"jsonrpc":"2.0","id":"end","method":"command","params":{"line":"quit"}}"#);
    let messages: Vec<Value> = std::iter::from_fn(|| client.read()).collect();
    assert!(messages.iter().any(|message| message["params"]["type"] == "ended"), "{messages:?}");
    assert!(messages.iter().any(|message| message["id"] == "end"), "{messages:?}");
    assert_eq!(other.read(), None);
    bench.control = None;
}

#[test]
fn a_client_must_know_the_token() {
    let bench = Bench::new();
    for (line, code) in [
        (r#"{"jsonrpc":"2.0","id":1,"method":"hello","params":{"version":1}}"#, 2),
        (
            r#"{"jsonrpc":"2.0","id":1,"method":"hello","params":{"version":1,"token":"0123456789abcdeg"}}"#,
            2,
        ),
        (r#"{"jsonrpc":"2.0","id":1,"method":"cpus"}"#, 2),
        (r#"{"id":1,"method":"hello"}"#, -32600),
        ("POST / HTTP/1.1", -32700),
    ] {
        let mut client = bench.connect();
        // The second line must have no effect.
        let request = r#"{"jsonrpc":"2.0","id":2,"method":"command","params":{"line":"quit"}}"#;
        client.send(&format!("{line}\n{request}"));
        assert_eq!(client.read().unwrap()["error"]["code"], code, "{line}");
        assert_eq!(client.read(), None, "{line}");
    }
    let mut client = bench.connect();
    let hello = json!({ "version": 2, "token": TOKEN });
    assert_eq!(client.fail("hello", hello), -32602);
    // A first line without an end must not use much memory.
    let mut client = bench.connect();
    let _ = client.output.write_all(&[b'x'; 10_000]);
    assert_eq!(client.read(), None);

    for token in [None, Some("short".to_owned())] {
        let result = Control::open(bench.emulator.clone(), bench.log.clone(), "0", token);
        assert!(matches!(result, Err(OpenError::NoToken)));
    }
}

#[cfg(unix)]
#[test]
fn a_unix_socket_needs_no_token() {
    use std::os::unix::net::UnixStream;

    let bench = Bench::new();
    let path = std::env::temp_dir().join(format!("hh-control-{}", std::process::id()));
    let path = path.to_str().unwrap();
    let control = Control::open(bench.emulator.clone(), bench.log.clone(), path, None).unwrap();
    assert_eq!(control.port(), None);
    let mut stream = UnixStream::connect(path).unwrap();
    // A request without `id` has no response.
    stream
        .write_all(b"{\"jsonrpc\":\"2.0\",\"method\":\"hello\",\"params\":{\"version\":1}}\n")
        .unwrap();
    stream.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"cpus\"}\n").unwrap();
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).unwrap();
    assert!(line.starts_with("{\"jsonrpc\":\"2.0\",\"id\":3,\"result\":["), "{line}");
}
