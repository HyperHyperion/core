// SPDX-License-Identifier: QPL-1.0

//! Tests that open real network adapters.
//!
//! They need administrator rights, and on Windows also the drivers. Thus a usual
//! test run ignores them. See `docs/NETWORK.md`.

use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::ops::Range;
use std::thread;
use std::time::{Duration, Instant};

use hh_host::network::{Adapter, AdapterConfig, Layer};

/// The length of an Ethernet header.
const ETHERNET: usize = 14;
/// The Ethernet address of the simulated guest.
const GUEST_MAC: [u8; 6] = [0x02, 0, 0, 0, 0, 0x02];
/// The length of the data area, for the MTU and an Ethernet header.
const BUFFER: usize = 1518;
/// The maximum time for the host to start the adapter and to reply.
const LIMIT: Duration = Duration::from_secs(20);
/// The UDP port of the simulated guest.
const PORT: u16 = 7;

/// Exchanges two fields of the same length.
///
/// - `data`: the packet or the frame.
/// - `first`: the position of the first field.
/// - `second`: the start of the second field.
fn swap(data: &mut [u8], first: Range<usize>, second: usize) {
    for (offset, index) in first.enumerate() {
        data.swap(index, second + offset);
    }
}

/// Changes a UDP packet from the host into its echo, and returns whether it did.
/// The checksums stay correct, because they do not depend on the sequence of the
/// fields.
///
/// - `packet`: an IP packet.
fn echo_packet(packet: &mut [u8]) -> bool {
    let is_udp = packet.len() > 28 && packet[0] == 0x45 && packet[9] == 17;
    if !is_udp || packet[22..24] != PORT.to_be_bytes() {
        return false;
    }
    swap(packet, 12..16, 16);
    swap(packet, 20..22, 22);
    true
}

/// Changes an Ethernet frame from the host into the reply of the guest, and returns
/// whether there is a reply. It replies to ARP requests and to UDP packets.
///
/// - `frame`: an Ethernet frame.
/// - `guest`: the IP address of the guest.
fn reply_to_frame(frame: &mut [u8], guest: Ipv4Addr) -> bool {
    let replies = match frame[12..14] {
        [0x08, 0x00] => echo_packet(&mut frame[ETHERNET..]),
        [0x08, 0x06] if frame[20..22] == [0, 1] && frame[38..42] == guest.octets() => {
            frame[21] = 2;
            swap(frame, 22..32, 32);
            frame[22..28].copy_from_slice(&GUEST_MAC);
            true
        }
        _ => false,
    };
    if replies {
        frame.copy_within(6..12, 0);
        frame[6..12].copy_from_slice(&GUEST_MAC);
    }
    replies
}

/// Opens an adapter, sends UDP data from the host to a simulated guest, and makes
/// sure that the echo comes back. Then it stops the adapter.
///
/// - `config`: the properties of the adapter, without addresses.
/// - `network`: the third byte of the network address, different for each test.
fn exchange(mut config: AdapterConfig, network: u8) {
    let guest = Ipv4Addr::new(10, 213, network, 2);
    // The network can have only two computers.
    let prefix = if config.peer.is_some() { 32 } else { 24 };
    config.addresses.push((Ipv4Addr::new(10, 213, network, 1).into(), prefix));
    let layer = config.layer;
    let adapter = Adapter::open(&config).unwrap();
    if let Some(name) = &config.name {
        assert_eq!(&adapter.name().unwrap(), name);
    }

    thread::scope(|scope| {
        let replies = scope.spawn(|| {
            let mut buffer = [0; BUFFER];
            let mut replies = 0;
            while let Some(length) = adapter.receive(&mut buffer).unwrap() {
                let data = &mut buffer[..length];
                let is_reply = match layer {
                    Layer::Ip => echo_packet(data),
                    Layer::Ethernet => reply_to_frame(data, guest),
                };
                if is_reply {
                    adapter.send(data).unwrap();
                    replies += 1;
                }
            }
            replies
        });
        let echo = echo_from(guest);
        // The thread stops only if `stop` ends the wait for data.
        adapter.stop().unwrap();
        assert!(replies.join().unwrap() > 0);
        assert_eq!(echo.as_deref(), Some(MESSAGE));
    });
    assert_eq!(adapter.receive(&mut [0; BUFFER]).unwrap(), None);
}

/// The data that the host sends to the guest.
const MESSAGE: &[u8] = b"HyperHyperion";

/// Sends data to the guest until the echo comes back, and returns the echo.
///
/// - `guest`: the IP address of the guest.
fn echo_from(guest: Ipv4Addr) -> Option<Vec<u8>> {
    let socket = UdpSocket::bind("0.0.0.0:0").unwrap();
    let wait = Duration::from_millis(200);
    socket.set_read_timeout(Some(wait)).unwrap();
    let mut buffer = [0; 64];
    for _ in 0..LIMIT.as_millis() / wait.as_millis() {
        // The host refuses to send until the address of the adapter is ready.
        if socket.send_to(MESSAGE, (guest, PORT)).is_err() {
            thread::sleep(wait);
        } else if let Ok((length, source)) = socket.recv_from(&mut buffer) {
            assert_eq!(source, (guest, PORT).into());
            return Some(buffer[..length].to_vec());
        }
    }
    None
}

#[test]
#[ignore = "opens a network adapter"]
fn the_host_finds_the_guest_through_a_route() {
    let mut config = AdapterConfig::new(Layer::Ethernet);
    config.name = Some("hhtest-route".into());
    config.mac = Some([0x02, 0x48, 0x48, 0, 0, 0x10]);
    config.routes = vec![(Ipv4Addr::new(10, 214, 0, 0), 24)];
    config.addresses.push((Ipv4Addr::new(10, 213, 9, 1).into(), 24));
    let adapter = Adapter::open(&config).unwrap();
    assert_eq!(adapter.mac().unwrap(), config.mac.unwrap());
    let socket = UdpSocket::bind("0.0.0.0:0").unwrap();
    let guest = Ipv4Addr::new(10, 214, 0, 2);
    let begin = Instant::now();
    let mut buffer = [0; BUFFER];
    thread::scope(|scope| {
        let found = scope.spawn(|| {
            while let Some(length) = adapter.receive(&mut buffer).unwrap() {
                // The host asks for the Ethernet address of the guest.
                let frame = &buffer[..length];
                if frame[12..14] == [0x08, 0x06] && frame[38..42] == guest.octets() {
                    return true;
                }
            }
            false
        });
        while !found.is_finished() && begin.elapsed() < LIMIT {
            let _ = socket.send_to(MESSAGE, (guest, PORT));
            thread::sleep(Duration::from_millis(100));
        }
        adapter.stop().unwrap();
        assert!(found.join().unwrap());
    });
}

#[test]
#[ignore = "opens a network adapter"]
fn ip_packets_go_in_both_directions() {
    let mut config = AdapterConfig::new(Layer::Ip);
    config.name = Some("hhtest-ip".into());
    exchange(config, 1);
}

#[test]
#[ignore = "opens a network adapter"]
fn the_host_gets_its_ipv6_address() {
    let address: IpAddr = "fd00:213::1".parse().unwrap();
    let mut config = AdapterConfig::new(Layer::Ip);
    config.addresses.push((address, 64));
    let _adapter = Adapter::open(&config).unwrap();
    // The host examines if the address is unique before a program can use it.
    let wait = Duration::from_millis(200);
    let ready = (0..LIMIT.as_millis() / wait.as_millis()).any(|_| {
        thread::sleep(wait);
        UdpSocket::bind((address, 0)).is_ok()
    });
    assert!(ready);
}

#[test]
#[ignore = "opens a network adapter"]
fn ethernet_frames_go_in_both_directions() {
    let mut config = AdapterConfig::new(Layer::Ethernet);
    config.name = Some("hhtest-eth".into());
    config.mtu = 1400;
    exchange(config, 2);
}

/// An adapter that the user made stays on the host after the program closes it.
#[test]
#[cfg(windows)]
#[ignore = "opens a network adapter"]
fn an_adapter_of_the_user_stays() {
    const NAME: &str = "hhtest-user";
    let open = |keep: bool| {
        let builder = tun_rs::DeviceBuilder::new().layer(tun_rs::Layer::L2).name(NAME);
        drop(builder.persist(keep).build_sync().unwrap());
    };
    let exists = || getifaddrs::getifaddrs().unwrap().any(|i| i.description == NAME);

    open(true);
    let mut config = AdapterConfig::new(Layer::Ethernet);
    config.name = Some(NAME.into());
    drop(Adapter::open(&config).unwrap());
    let stays = exists();
    open(false);
    assert!(stays);
    assert!(!exists());
}

#[test]
#[ignore = "opens a network adapter"]
fn a_network_can_have_only_the_host_and_the_guest() {
    let mut config = AdapterConfig::new(Layer::Ip);
    config.peer = Some(Ipv4Addr::new(10, 213, 3, 2));
    exchange(config, 3);
}
