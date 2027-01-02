// SPDX-License-Identifier: QPL-1.0

//! Tests of the web server with clients on a TCP port.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hh_control::{EventLog, WebServer};
use hh_system::config::MachineConfig;
use hh_system::{Emulator, Event, Extension, Listener, Symbols};
use serde_json::{Value, json};

/// A system with a web server.
struct Bench {
    server: Arc<WebServer>,
    log: Arc<EventLog>,
    emulator: Emulator,
}

impl Bench {
    /// Starts a system with one CPU and a console. The server does not operate.
    fn new() -> Self {
        let log = Arc::new(EventLog::new(None));
        let mut config = MachineConfig::default();
        for (name, value) in [("archlvl", "z/Arch"), ("mainsize", "1")] {
            config.set(name, &[value]).unwrap().unwrap();
        }
        let emulator = Emulator::new(&config, Arc::new(Symbols::new()), log.clone()).unwrap();
        emulator.command("attach 0009 3215-C").unwrap();
        let server = Arc::new(WebServer::new(log.clone()));
        let extension: Arc<dyn Extension> = server.clone();
        emulator.extend(&extension);
        Self { server, log, emulator }
    }

    /// Starts a system and its server.
    ///
    /// - `access`: the arguments after the port.
    fn start(access: &str) -> Self {
        let bench = Self::new();
        bench.emulator.command(&format!("httpport 0 {access}")).unwrap();
        bench
    }

    /// Sends a request, and returns the number of the result, the headers and the contents.
    ///
    /// - `request`: the request without the empty line.
    /// - `body`: the contents.
    fn send(&self, request: &str, body: &str) -> (u16, String, String) {
        let mut stream = TcpStream::connect(("127.0.0.1", self.server.port().unwrap())).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        let length = body.len();
        write!(stream, "{request}\r\nContent-Length: {length}\r\n\r\n{body}").unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        let (head, body) = response.split_once("\r\n\r\n").unwrap();
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        (status, head.to_owned(), body.to_owned())
    }

    /// Gets a page, and returns the number of the result and the contents.
    ///
    /// - `path`: the address.
    fn get(&self, path: &str) -> (u16, String) {
        let (status, _, body) = self.send(&format!("GET {path} HTTP/1.1\r\nHost: localhost"), "");
        (status, body)
    }

    /// Gets a page with JSON.
    ///
    /// - `name`: the name of the page.
    fn json(&self, name: &str) -> Value {
        let (status, body) = self.get(&format!("/cgi-bin/api/v1/{name}"));
        assert_eq!(status, 200, "{body}");
        serde_json::from_str(&body).unwrap()
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        self.emulator.end();
    }
}

#[test]
fn the_pages_show_the_machine() {
    let bench = Bench::start("");
    for command in ["gpr 3=1234", "r 1000=C1C2C3C4"] {
        bench.emulator.command(command).unwrap();
    }
    assert_eq!(bench.json("")["APIs"][0], "version");
    let cpu = bench.json("cpus")["cpus"][0].take();
    assert_eq!((&cpu["cpuid"], &cpu["started"]), (&json!("CPU0000"), &json!(false)));
    assert_eq!(cpu["general_registers"]["GR3"], "0000000000001234");
    assert_eq!(cpu["access_registers"]["AR15"], "00000000");
    assert_eq!(bench.json("psw")["psw"].as_str().unwrap().len(), 34);
    assert_eq!(bench.json("rates"), json!({ "mipsrate": 0, "siosrate": 0 }));
    let device = bench.json("devices")["devices"][0].take();
    assert_eq!((&device["devnum"], &device["devclass"]), (&json!("0009"), &json!("CON")));
    let storage = bench.json("storage?address=1000&fullwords=2");
    assert_eq!(storage["storage"], "C1C2C3C400000000");

    let status = |path: &str| bench.get(path).0;
    assert_eq!(status("/cgi-bin/api/v1/storage?address=FFFFFFFFFFFFFFF0"), 400);
    assert_eq!(status("/cgi-bin/api/v1/storage?fullwords=16385"), 400);
    assert_eq!(status("/cgi-bin/api/v1/nonsense"), 404);
    assert!(bench.get("/cgi-bin/xml/rates").1.contains("<arch>2</arch>"));
}

#[test]
fn a_client_does_commands() {
    let bench = Bench::start("");
    bench.log.event(Event::Message("one\ntwo".to_owned()));
    assert_eq!(bench.json("syslog?msgcount=1")["syslog"], json!(["two"]));
    // All operators see the response.
    let log = bench.json("syslog?command=archlvl&msgcount=2");
    assert_eq!(log["syslog"], json!(["two", "ARCHLVL z/Arch"]));
    let head = "POST /cgi-bin/tasks/cmd HTTP/1.1\r\nHost: localhost";
    let (status, _, body) = bench.send(head, "cmd=help+%3Cx%3E");
    assert_eq!(status, 200);
    assert!(body.contains("&lt;x&gt;") && !body.contains("<x>"), "{body}");

    // A page of a different site cannot do a command.
    for header in ["Origin: http://a.example", "Sec-Fetch-Site: cross-site"] {
        assert_eq!(bench.send(&format!("{head}\r\n{header}"), "cmd=quit").0, 403);
    }
    let browser = "GET /cgi-bin/tasks/cmd?cmd=quit HTTP/1.1\r\nUser-Agent: Mozilla/5.0";
    assert_eq!(bench.send(browser, "").0, 403);
    assert_eq!(bench.send("GET / HTTP/1.1\r\nHost: a.example", "").0, 403);
}

#[test]
fn a_password_is_necessary() {
    let bench = Bench::start("auth me a:b");
    let send = |header: &str| {
        bench.send(&format!("GET /cgi-bin/api/v1/psw HTTP/1.1\r\nHost: a.example\r\n{header}"), "")
    };
    let (status, head, _) = send("Accept: */*");
    assert_eq!(status, 401);
    assert!(head.contains("WWW-Authenticate: Basic"));
    // `bWU6YTpj` is `me:a:c`, and `bWU6YTpi` is `me:a:b`.
    let begin = Instant::now();
    assert_eq!(send("Authorization: Basic bWU6YTpj").0, 401);
    assert!(begin.elapsed() >= Duration::from_secs(1));
    assert_eq!(send("Authorization: Basic bWU6YTpi").0, 200);
}

#[test]
fn the_server_gives_files() {
    let directory = std::env::temp_dir().join(format!("hh-web-{}", std::process::id()));
    let root = directory.join("root");
    fs::create_dir_all(&root).unwrap();
    fs::write(directory.join("secret.txt"), "secret").unwrap();
    fs::write(root.join("a.css"), "text").unwrap();
    let bench = Bench::new();
    let command = |line: &str| bench.emulator.command(line);
    command(&format!("http root \"{}\"", root.display())).unwrap();
    command("httpport 0").unwrap();
    assert!(bench.get("/").1.contains("<title>HyperHyperion</title>"));
    let (status, head, body) = bench.send("GET /a.css HTTP/1.0", "");
    assert_eq!((status, body.as_str()), (200, "text"));
    assert!(head.contains("Content-Type: text/css"));
    for path in ["/../secret.txt", "/%2e%2e/secret.txt", "/", "/b"].map(|path| bench.get(path)) {
        assert!(path.0 == 404 || path.1.contains("HyperHyperion"), "{path:?}");
    }
    fs::write(root.join("index.html"), "own").unwrap();
    assert_eq!(bench.get("/").1, "own");
    drop(bench);
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn the_operator_controls_the_server() {
    let bench = Bench::new();
    let command = |line: &str| bench.emulator.command(line);
    assert!(command("http start").is_err());
    assert!(command("http port 70000").is_err());
    assert!(command("http port 0 auth me").is_err());
    assert!(command("http root /does/not/exist").is_err());
    assert!(command("HTTP PORT 0").unwrap().is_empty());
    command("http start").unwrap();
    assert!(command("http start").is_err() && command("httpport 0").is_err());
    assert_eq!(command("http").unwrap()[0], "the web server operates");
    assert!(command("help").unwrap().iter().any(|line| line.starts_with("httproot")));
    assert!(command("help httpport").unwrap()[0].contains("NOAUTH"));
    command("http stop").unwrap();
    assert!(command("http stop").is_err());
    assert_eq!(bench.server.port(), None);
}
