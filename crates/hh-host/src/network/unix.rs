// SPDX-License-Identifier: QPL-1.0

//! Adapters on Linux, which has a TUN/TAP driver in the kernel.

use std::io;

use tun_rs::SyncDevice;

use super::{AdapterConfig, Layer};

/// Opens the device, without its addresses.
///
/// - `config`: the properties of the adapter.
pub(super) fn open(config: &AdapterConfig) -> io::Result<SyncDevice> {
    let device = config.builder().mtu(config.mtu).build_sync()?;
    device.set_nonblocking(true)?;
    Ok(device)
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

/// Sends data if the queue has space.
///
/// - `device`: the device.
/// - `data`: the packet or the frame.
pub(super) fn try_send(device: &SyncDevice, data: &[u8]) -> io::Result<usize> {
    device.send(data)
}
