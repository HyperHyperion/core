// SPDX-License-Identifier: QPL-1.0

use super::*;

/// Reads the arguments of a card.
///
/// - `line`: the arguments.
fn read(line: &str) -> (CardConfig, Option<u8>) {
    configure(&line.split_whitespace().map(str::to_owned).collect::<Vec<_>>()).unwrap()
}

#[test]
fn the_options_describe_the_network() {
    let (config, path) = read("iface /dev/net/tun IFNAME tap5 hwaddr 02:00:00:00:00:09 debug");
    assert_eq!((config.name.as_deref(), path), (Some("tap5"), None));
    assert_eq!(config.mac, Some(MacAddress([2, 0, 0, 0, 0, 9])));
    let (config, path) = read("mtu 1492 chpid e1 ipaddr 10.1.1.1/24 ipaddr6 fe80::1/64");
    assert_eq!((config.mtu, path), (Some(1492), Some(0xE1)));
    let address = |text: &str| text.parse::<IpAddr>().unwrap();
    assert_eq!(config.addresses, [(address("10.1.1.1"), 24), (address("fe80::1"), 64)]);
    for (line, prefix) in [
        ("ipaddr 10.1.1.1", 32),
        ("netmask 255.255.0.0 ipaddr 10.1.1.1", 16),
        ("ipaddr 10.1.1.1 netmask 0.0.0.0", 0),
    ] {
        assert_eq!(read(line).0.addresses, [(address("10.1.1.1"), prefix)], "{line}");
    }
}
