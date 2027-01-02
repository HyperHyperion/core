// SPDX-License-Identifier: QPL-1.0

//! Adapters on Windows, which has no TUN/TAP driver of its own.
//!
//! Wintun moves IP packets, and TAP-Windows moves Ethernet frames.

use std::io;
use std::net::Ipv4Addr;
use std::path::PathBuf;

use tun_rs::SyncDevice;

use super::{AdapterConfig, Layer};

/// Opens the device, without its addresses.
///
/// - `config`: the properties of the adapter.
pub(super) fn open(config: &AdapterConfig) -> io::Result<SyncDevice> {
    let mut builder = config.builder();
    if !config.is_prepared {
        builder = builder.mtu_v4(config.mtu);
        // IPv6 has its own MTU, and the host can have IPv6 off.
        if config.has_ipv6() {
            builder = builder.mtu_v6(config.mtu);
        }
    }
    let builder = match config.layer {
        Layer::Ip => builder.wintun_file(wintun_library()?),
        // The library deletes the adapter when it closes, unless it is persistent.
        // Do not delete an adapter that the user made.
        Layer::Ethernet => builder.persist(exists(config.name.as_deref())?),
    };
    builder.build_sync()
}

/// Gives the host its address on a network that has only the host and the guest.
///
/// Windows has no address of the other computer. Thus this function makes the network as large
/// as necessary to contain the two addresses.
///
/// - `device`: the device.
/// - `address`: the address of the host.
/// - `prefix`: the prefix length of the network.
/// - `peer`: the address of the guest.
pub(super) fn connect_peer(
    device: &SyncDevice,
    address: Ipv4Addr,
    prefix: u8,
    peer: Ipv4Addr,
) -> io::Result<()> {
    let common = (address.to_bits() ^ peer.to_bits()).leading_zeros() as u8;
    device.add_address_v4(address, prefix.min(common))
}

/// Returns what the user can do if the adapter does not open.
///
/// - `layer`: the type of data that the adapter moves.
pub(super) const fn hint(layer: Layer) -> &'static str {
    match layer {
        Layer::Ip => "Make sure that you run the program as an administrator",
        Layer::Ethernet => {
            "Make sure that the TAP-Windows driver is installed and that you run the program as an \
             administrator"
        }
    }
}

/// Receives data if it is available.
///
/// - `device`: the device.
/// - `buffer`: the area for the data.
pub(super) fn try_receive(device: &SyncDevice, buffer: &mut [u8]) -> io::Result<usize> {
    device.try_recv(buffer)
}

/// Sends data if the queue has space.
///
/// - `device`: the device.
/// - `data`: the packet or the frame.
pub(super) fn try_send(device: &SyncDevice, data: &[u8]) -> io::Result<usize> {
    device.try_send(data)
}

/// Returns the full path of `wintun.dll`, which must be adjacent to the program.
///
/// Without a full path, Windows also looks in the current directory. A different
/// user can put a file there, and this program has administrator rights.
fn wintun_library() -> io::Result<String> {
    let path: PathBuf = std::env::current_exe()?.with_file_name("wintun.dll");
    if !path.is_file() {
        let text = format!("{} does not exist. Get it from https://www.wintun.net", path.display());
        return Err(io::Error::new(io::ErrorKind::NotFound, text));
    }
    path.into_os_string().into_string().map_err(|path| {
        let text = format!("the path {} is not valid Unicode", path.display());
        io::Error::new(io::ErrorKind::InvalidInput, text)
    })
}

/// Returns whether the host has an adapter with this name.
///
/// - `name`: the name that Windows shows to the user.
fn exists(name: Option<&str>) -> io::Result<bool> {
    let Some(name) = name else { return Ok(false) };
    // On Windows, the description is the name that the user sees.
    Ok(getifaddrs::getifaddrs()?.any(|interface| interface.description == name))
}
