// SPDX-License-Identifier: QPL-1.0

//! Measures how many packets each second an adapter receives from the host.

use std::net::{Ipv4Addr, UdpSocket};
use std::thread;
use std::time::{Duration, Instant};

use hh_host::network::{Adapter, AdapterConfig, Layer};

/// The time of one measurement.
const TIME: Duration = Duration::from_secs(3);
/// The length of the UDP data, which fills a packet of 1500 bytes.
const DATA: [u8; 1472] = [0; 1472];

/// Measures one type of adapter.
///
/// - `layer`: the type of data that the adapter moves.
/// - `network`: the third byte of the network address.
fn measure(layer: Layer, network: u8) -> std::io::Result<()> {
    let mut config = AdapterConfig::new(layer);
    let host = Ipv4Addr::new(10, 214, network, 1);
    config.addresses.push((host.into(), 24));
    let adapter = Adapter::open(&config)?;
    // The host sends a broadcast without an ARP request.
    let guest = (Ipv4Addr::new(10, 214, network, 255), 9);
    // Windows needs some seconds until the address is ready. Before that, the data
    // goes to a different adapter.
    let socket = loop {
        match UdpSocket::bind((host, 0)) {
            Ok(socket) => break socket,
            Err(_) => thread::sleep(Duration::from_millis(100)),
        }
    };
    socket.set_broadcast(true)?;

    let packets = thread::scope(|scope| {
        let receiver = scope.spawn(|| {
            let (mut buffer, mut packets) = ([0; 1518], 0_u32);
            while adapter.receive(&mut buffer)?.is_some() {
                packets += 1;
            }
            std::io::Result::Ok(packets)
        });
        let start = Instant::now();
        while start.elapsed() < TIME {
            // The host discards packets if the queue is full.
            let _ = socket.send_to(&DATA, guest);
        }
        adapter.stop()?;
        receiver.join().expect("the receiver does not panic")
    })?;
    println!("{layer:?}: {:.0} packets each second", f64::from(packets) / TIME.as_secs_f64());
    Ok(())
}

/// Measures the two types of adapters.
fn main() -> std::io::Result<()> {
    measure(Layer::Ip, 1)?;
    measure(Layer::Ethernet, 2)
}
