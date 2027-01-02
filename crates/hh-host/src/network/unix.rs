// SPDX-License-Identifier: QPL-1.0

//! Adapters on Linux, which has a TUN/TAP driver in the kernel.

use std::io;
use std::net::Ipv4Addr;

use tun_rs::SyncDevice;

use super::{AdapterConfig, Layer};

/// Opens the device, without its addresses.
///
/// - `config`: the properties of the adapter.
pub(super) fn open(config: &AdapterConfig) -> io::Result<SyncDevice> {
    let builder = config.builder();
    let builder = if config.is_prepared { builder } else { builder.mtu(config.mtu) };
    let device = builder.build_sync()?;
    device.set_nonblocking(true)?;
    Ok(device)
}

/// Gives the host its address on a network that has only the host and the guest.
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
    device.set_network_address(address, prefix, Some(peer))
}

/// Returns what the user can do if the adapter does not open.
pub(super) const fn hint(_: Layer) -> &'static str {
    "Make sure that /dev/net/tun exists and that you have the CAP_NET_ADMIN capability"
}

/// Receives data if it is available.
///
/// - `device`: the device.
/// - `buffer`: the area for the data.
pub(super) fn try_receive(device: &SyncDevice, buffer: &mut [u8]) -> io::Result<usize> {
    device.recv(buffer)
}

/// Sends data if the queue has space. The type of the error is `NetworkDown` if the adapter is
/// not in operation.
///
/// - `device`: the device.
/// - `data`: the packet or the frame.
pub(super) fn try_send(device: &SyncDevice, data: &[u8]) -> io::Result<usize> {
    /// The kernel reports an input or output error for an adapter that is not in operation.
    const EIO: i32 = 5;
    device.send(data).map_err(|error| match error.raw_os_error() {
        Some(EIO) => {
            io::Error::new(io::ErrorKind::NetworkDown, "the network adapter is not in operation")
        }
        _ => error,
    })
}
