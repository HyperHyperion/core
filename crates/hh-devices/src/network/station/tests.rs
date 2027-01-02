// SPDX-License-Identifier: QPL-1.0

//! Tests of a LAN adapter without a host.

use std::net::Ipv4Addr;
use std::thread;

use super::*;

/// The address of the program.
const MAC: MacAddress = MacAddress([2, 0, 0, 0, 0, 9]);
/// A group of computers.
const GROUP: MacAddress = MacAddress([1, 0, 0x5E, 0, 0, 1]);

/// Makes an adapter.
///
/// - `table`: the text of the table.
fn adapter(table: &str) -> Exchange {
    let exchange = Exchange::new(&Table::read(table).unwrap());
    for port in &exchange.ports {
        port.mac.set(MAC).unwrap();
    }
    exchange
}

/// Makes a block.
///
/// - `frames`: the type and the data of each frame.
fn block(frames: &[(u8, &[u8])]) -> Vec<u8> {
    let mut block = Vec::new();
    for (kind, data) in frames {
        append(&mut block, *kind, 3, data);
    }
    block.extend([0; END]);
    block
}

/// Makes a command.
///
/// - `code`: the code.
/// - `parameters`: the parameters.
fn command(code: u8, parameters: &[u8]) -> Vec<u8> {
    [&[code, 0, 0, 7, 1, 2, 0, 0], parameters].concat()
}

/// Makes an IP packet in an Ethernet frame.
///
/// - `to`: the last byte of the IP address.
/// - `mac`: the Ethernet address.
fn packet(to: u8, mac: MacAddress) -> Vec<u8> {
    let mut frame = [&mac.0, [8; 6].as_slice(), &[8, 0], &[0; 20]].concat();
    frame[30..34].copy_from_slice(&[10, 0, 0, to]);
    frame
}

impl Exchange {
    /// Gives a frame from the network to the adapter, which sends no answer.
    ///
    /// - `port`: the port.
    /// - `data`: the frame.
    fn arrive(&self, port: usize, data: &[u8]) {
        self.deliver(port, data, &|answer| panic!("the adapter sends {answer:?}"));
    }

    /// Writes a block, and returns the frames that the adapter sends.
    ///
    /// - `connection`: the position of the connection.
    /// - `frames`: the type and the data of each frame.
    fn put(&self, connection: usize, frames: &[(u8, &[u8])]) -> Result<Vec<Vec<u8>>, WriteError> {
        let mut sent = Vec::new();
        let send = |data: &[u8]| {
            sent.push(data.to_vec());
            Ok(())
        };
        self.write(connection, &mut block(frames), &|| true, send)?;
        Ok(sent)
    }

    /// Does a command and returns the reply.
    ///
    /// - `connection`: the position of the connection.
    /// - `data`: the command.
    fn ask(&self, connection: usize, data: &[u8]) -> Vec<u8> {
        assert!(self.put(connection, &[(COMMAND, data)]).unwrap().is_empty());
        let reply = self.get(connection);
        assert_eq!(usize::from(u16::from_be_bytes([reply[0], reply[1]])), reply.len());
        assert_eq!(reply[2..4], [COMMAND, 3]);
        reply[HEADER..].to_vec()
    }

    /// Returns the data for the program.
    ///
    /// - `connection`: the position of the connection.
    fn get(&self, connection: usize) -> Vec<u8> {
        let mut data = Vec::new();
        self.connections[connection].inbox.take(&mut data, Duration::ZERO);
        data
    }

    /// Starts a connection.
    ///
    /// - `connection`: the position of the connection.
    fn start(&self, connection: usize) {
        self.ask(connection, &command(0x07, &[0x50, 0]));
        self.ask(connection, &command(0x01, &[]));
    }
}

#[test]
fn a_command_gets_a_reply() {
    let adapter = adapter("0E20 IP 1 PRI");
    let common = [0, 7, 0, 0];
    let port = [&common[..], &[1, 1]].concat();
    for (code, length, field) in [(0x07, 20, &port), (0x08, 16, &port), (0x33, 16, &port)] {
        let reply = adapter.ask(0, &command(code, &[5; 30]));
        assert_eq!((reply.len(), reply[0], &reply[2..8]), (length, code, field.as_slice()));
        assert!(reply[8..].iter().all(|&byte| byte == 5));
    }
    assert_eq!(adapter.ask(0, &command(0x01, &[]))[2..], [0, 7, 0, 0, 0, 0]);
    let assists = adapter.ask(0, &command(0xB2, &[0; 8]));
    assert_eq!(assists[8..], [0, 32, 0, 0x46, 0, 0x46, 0, 4]);
    let statistics = adapter.ask(0, &command(0x04, &[]));
    assert_eq!((statistics.len(), &statistics[18..24]), (60, MAC.0.as_slice()));

    // The adapter ignores a command of a different computer.
    assert!(adapter.put(0, &[(COMMAND, &[7, 1, 0, 0, 0, 0, 0, 0])]).unwrap().is_empty());
    assert!(adapter.get(0).is_empty());
}

#[test]
fn a_block_can_be_incorrect() {
    let adapter = adapter("0E20 IP 0");
    let fail = |block: &[u8], error: io::ErrorKind| {
        adapter.write(0, &mut block.to_vec(), &|| true, |_| Err(error.into()))
    };
    let write = |block: &[u8]| fail(block, io::ErrorKind::BrokenPipe);
    assert!(write(&[]).is_ok() && write(&[0, 0]).is_ok());
    for (block, at) in [
        ([0].as_slice(), 0),
        (&[0, 3, 1, 0], 0),
        (&[0, 9, 0, 0, 1, 0], 0),
        (&[0, 8, 0, 0, 1, 0, 0, 0, 0, 0], 0),
        (&[0, 12, 0, 0, 1, 1, 0, 0, 0, 0, 0, 0, 0, 4, 0, 0], 12),
        (&[0, 17, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], 0),
    ] {
        assert!(matches!(write(block), Err(WriteError::Block(found)) if found == at), "{block:?}");
    }
    assert!(matches!(write(&block(&[(2, &[0; 20])])), Err(WriteError::Type(2))));
    assert!(matches!(write(&block(&[(ETHERNET, &[0; 20])])), Err(WriteError::Host(_))));
    // A frame is lost if the network of the host is not in operation.
    assert!(fail(&block(&[(ETHERNET, &[0; 20])]), io::ErrorKind::NetworkDown).is_ok());
}

#[test]
fn the_host_gets_complete_frames() {
    let adapter = adapter("0E20 IP 0");
    let other = [3; 20];
    let absent = [&[3; 6], [0; 6].as_slice(), &[3; 8]].concat();
    let sent = adapter.put(0, &[(ETHERNET, &other), (ETHERNET, &absent)]).unwrap();
    assert_eq!(sent, [other.to_vec(), [&[3; 6], MAC.0.as_slice(), &[3; 8]].concat()]);
}

#[test]
fn frames_go_to_the_correct_connection() {
    let adapter = adapter(
        "0E20 IP 0 SEC 10.0.0.1\n0E22 IP 0 PRI 10.0.0.2\n0E24 IP 0 NO 10.0.0.3\n0E26 IP 1 PRI",
    );
    let receiver = |to| {
        adapter.arrive(0, &packet(to, MAC));
        let found: Vec<_> = (0..4).filter(|&index| !adapter.get(index).is_empty()).collect();
        assert!(found.len() < 2);
        found.first().copied()
    };
    assert_eq!(receiver(1), None);
    adapter.start(0);
    // The secondary connection replaces the other ones until they start.
    assert_eq!([1, 2, 3, 4].map(receiver), [Some(0); 4]);
    (1..4).for_each(|index| adapter.start(index));
    assert_eq!([1, 2, 3, 4].map(receiver), [Some(0), Some(1), Some(2), Some(1)]);
    adapter.ask(1, &command(0x02, &[]));
    assert_eq!([2, 4].map(receiver), [Some(0); 2]);
    adapter.ask(1, &command(0x01, &[]));
    adapter.ask(0, &command(0x08, &[]));
    assert_eq!([1, 2].map(receiver), [Some(1); 2]);

    adapter.arrive(1, &packet(1, MAC));
    let expected = block(&[(ETHERNET, &packet(1, MAC))]);
    let data = adapter.get(3);
    assert_eq!((data[3], &data[4..]), (1, &expected[4..expected.len() - END]));
    adapter.arrive(1, &[0; 9]);
    adapter.arrive(1, &vec![0; LONGEST_BLOCK]);
    assert!(adapter.get(3).is_empty());
}

#[test]
fn the_program_selects_groups() {
    let adapter = adapter("0E20 IP 0 PRI");
    adapter.start(0);
    let gets = |mac| {
        adapter.arrive(0, &packet(1, mac));
        !adapter.get(0).is_empty()
    };
    let groups = |code, groups: &[u8]| {
        let mut data = vec![0, groups.len() as u8, 0, 0, 0, 0, 0, 0];
        for &group in groups {
            data.extend([224, 0, 0, group, 1, 0, 0x5E, 0, 0, group, 0, 0]);
        }
        adapter.ask(0, &command(code, &data))[RESULT..][..2].to_vec()
    };
    let other = MacAddress([1, 0, 0x5E, 0, 0, 2]);
    const RESULT: usize = 4;
    assert!(gets(GROUP) && gets(other));
    assert_eq!(groups(0xB4, &[1]), [0, 0]);
    assert!(gets(GROUP) && !gets(other) && gets(MAC) && gets(MacAddress([0xFF; 6])));
    assert_eq!(groups(0xB4, &[2, 1]), [0, 0]);
    assert!(gets(other));
    assert_eq!(groups(0xB5, &[1]), [0, 0]);
    assert!(!gets(GROUP));
    let many: Vec<u8> = (3..34).collect();
    assert_eq!(groups(0xB4, &many), [0, 0]);
    assert_eq!(groups(0xB4, &[34]), [0xFF; 2]);
}

#[test]
fn the_network_waits_for_the_program() {
    let adapter = adapter("0E20 IP 0 PRI");
    adapter.ask(0, &command(0x07, &[0x40, 0]));
    adapter.ask(0, &command(0x01, &[]));
    // Two blocks of 16384 bytes with the end contain 9 of these frames.
    let mut frame = packet(1, MAC);
    frame.resize(1700, 0);
    thread::scope(|scope| {
        scope.spawn(|| (0..18).for_each(|_| adapter.arrive(0, &frame)));
        let mut total = 0;
        while total < 18 * 1704 {
            let data = adapter.get(0);
            assert!(data.len() <= 9 * 1704);
            total += data.len();
            thread::yield_now();
        }
        assert_eq!(total, 18 * 1704);
    });
    // A new start removes the old frames.
    adapter.arrive(0, &frame);
    assert_eq!(adapter.ask(0, &command(0x07, &[0x50, 0])).len(), 10);
}

#[test]
fn a_host_adapter_has_the_routes_of_its_connections() {
    let table = Table::read(
        "0E20 IP 0 NO 10.1.0.2\n0E22 IP 1 PRI\nROUTE 0 10.2.0.0 255.255.0.0\n\
         HWADD 0 02:00:00:00:00:01",
    )
    .unwrap();
    let config = StationConfig { table, name: Some("tap5".into()), is_prepared: true };
    let host = config.host(0);
    assert_eq!((host.name.as_deref(), host.is_prepared), (Some("tap5"), true));
    assert_eq!(host.mac, Some([2, 0, 0, 0, 0, 1]));
    let routes = [(Ipv4Addr::new(10, 2, 0, 0), 16), (Ipv4Addr::new(10, 1, 0, 2), 32)];
    assert_eq!(host.routes, routes);
    let other = config.host(1);
    assert!(other.name.is_none() && !other.is_prepared && other.routes.is_empty());
}
