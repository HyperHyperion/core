// SPDX-License-Identifier: QPL-1.0

//! Tests of the socket servers.

use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use hh_host::socket::{Flow, SocketServer};

/// Opens a server on a port that the host selects. The receiver gets a message for each client.
///
/// - `flow`: the direction of the data.
fn server(flow: Flow) -> (SocketServer, mpsc::Receiver<()>) {
    let (sender, connected) = mpsc::channel();
    let server = SocketServer::bind("127.0.0.1:0", flow, move || sender.send(()).is_ok());
    (server.expect("the address is free"), connected)
}

/// Connects a client to a server.
///
/// - `server`: the server.
fn connect(server: &SocketServer) -> TcpStream {
    TcpStream::connect(("127.0.0.1", server.port().unwrap())).unwrap()
}

/// Waits until a condition is true.
///
/// - `condition`: the condition.
fn wait_for(condition: impl Fn() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(start.elapsed() < Duration::from_secs(10), "the condition stays false");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Reads all data of the current client.
///
/// - `server`: the server.
fn read_all(server: &SocketServer) -> Vec<u8> {
    let (mut all, mut part) = (Vec::new(), [0; 4]);
    loop {
        match server.read(&mut part) {
            Ok(0) => return all,
            Ok(count) => all.extend(&part[..count]),
            Err(error) => assert_eq!(error.kind(), ErrorKind::WouldBlock),
        }
    }
}

#[test]
fn a_server_reads_one_client_after_the_other() {
    let (server, connected) = server(Flow::FromClient);
    assert_eq!(server.read(&mut [0]).unwrap_err().kind(), ErrorKind::NotConnected);
    let (mut first, mut second) = (connect(&server), connect(&server));
    second.write_all(b"second").unwrap();
    first.write_all(b"first").unwrap();
    connected.recv().unwrap();
    assert!(connected.try_recv().is_err(), "the second client must wait");
    drop(first);
    assert_eq!(read_all(&server), b"first");
    connected.recv().unwrap();
    assert!(server.is_connected());
    drop(second);
    assert_eq!(read_all(&server), b"second");
    assert!(!server.is_connected());
}

#[test]
fn a_server_writes_until_the_client_goes_away() {
    let (server, connected) = server(Flow::ToClient);
    let mut client = connect(&server);
    connected.recv().unwrap();
    server.write_all(b"data").unwrap();
    let mut data = [0; 4];
    client.read_exact(&mut data).unwrap();
    assert_eq!(&data, b"data");
    drop(client);
    wait_for(|| !server.is_connected());
    assert_eq!(server.write_all(b"data").unwrap_err().kind(), ErrorKind::NotConnected);
}

#[test]
fn a_closed_server_releases_its_address() {
    let (server, connected) = server(Flow::ToClient);
    let address = format!("127.0.0.1:{}", server.port().unwrap());
    let mut client = connect(&server);
    connected.recv().unwrap();
    drop(server);
    assert_eq!(client.read(&mut [0]).unwrap(), 0);
    drop(client);
    // A server without a client waits for a client while it closes.
    for _ in 0..2 {
        drop(SocketServer::bind(&address, Flow::FromClient, || true).unwrap());
    }
}

#[cfg(unix)]
#[test]
fn a_socket_can_have_a_path() {
    let path = std::env::temp_dir().join(format!("hh-host-{}", std::process::id()));
    let name = path.to_str().unwrap();
    for text in [b"one", b"two"] {
        let server = SocketServer::bind(name, Flow::FromClient, || true).unwrap();
        let mut client = std::os::unix::net::UnixStream::connect(&path).unwrap();
        client.write_all(text).unwrap();
        drop(client);
        wait_for(|| server.is_connected());
        assert_eq!(read_all(&server), text);
    }
    assert!(!path.exists());
}

#[test]
fn a_bad_address_is_an_error() {
    for address in ["telnet", "127.0.0.1:x", "127.0.0.1:70000"] {
        assert!(SocketServer::bind(address, Flow::FromClient, || true).is_err(), "{address}");
    }
}
