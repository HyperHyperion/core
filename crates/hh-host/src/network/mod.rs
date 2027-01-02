// SPDX-License-Identifier: QPL-1.0

//! Virtual network adapters that connect the guest to the host.

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(windows), path = "unix.rs")]
mod platform;

use std::io;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::{AtomicBool, Ordering};

use route_manager::{Route, RouteManager};
use tun_rs::{DeviceBuilder, InterruptEvent, SyncDevice};

/// The type of data that an adapter moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    /// IP packets, without an Ethernet header (TUN).
    Ip,
    /// Ethernet frames, without a frame check sequence (TAP).
    Ethernet,
}

impl From<Layer> for tun_rs::Layer {
    /// Changes the layer into the type that the driver library uses.
    ///
    /// - `layer`: the layer.
    fn from(layer: Layer) -> Self {
        match layer {
            Layer::Ip => Self::L3,
            Layer::Ethernet => Self::L2,
        }
    }
}

/// The properties of an adapter.
#[derive(Debug, Clone)]
pub struct AdapterConfig {
    /// The type of data that the adapter moves.
    pub layer: Layer,
    /// The name of the adapter on the host. If there is no name, the host or the
    /// driver library selects one.
    pub name: Option<String>,
    /// The maximum length of an IP packet, in bytes.
    pub mtu: u16,
    /// The addresses of the host on this network, with their prefix lengths.
    pub addresses: Vec<(IpAddr, u8)>,
    /// The address of the guest, if the network has only the host and the guest. The first
    /// address of the host must then be an IPv4 address.
    pub peer: Option<Ipv4Addr>,
    /// The Ethernet address of the host on this network. If there is none, the host or the
    /// driver selects it.
    pub mac: Option<[u8; 6]>,
    /// The networks to which the host sends data through this adapter, with their prefix
    /// lengths.
    pub routes: Vec<(Ipv4Addr, u8)>,
    /// The user prepared the adapter. Thus [`Adapter::open`] does not change its MTU, its
    /// addresses, its routes and its state.
    pub is_prepared: bool,
}

impl AdapterConfig {
    /// The usual maximum length of an IP packet on Ethernet.
    pub const DEFAULT_MTU: u16 = 1500;

    /// Makes a configuration with no name, no addresses and the usual MTU.
    ///
    /// - `layer`: the type of data that the adapter moves.
    pub const fn new(layer: Layer) -> Self {
        Self {
            layer,
            name: None,
            mtu: Self::DEFAULT_MTU,
            addresses: Vec::new(),
            peer: None,
            mac: None,
            routes: Vec::new(),
            is_prepared: false,
        }
    }

    /// Returns whether the host has an IPv6 address on this network.
    #[cfg_attr(not(windows), expect(dead_code, reason = "only Windows has an MTU for IPv6"))]
    fn has_ipv6(&self) -> bool {
        self.addresses.iter().any(|(address, _)| address.is_ipv6())
    }

    /// Makes the builder with the properties that are the same on all hosts.
    fn builder(&self) -> DeviceBuilder {
        let builder = DeviceBuilder::new().layer(self.layer.into());
        let builder = match &self.name {
            Some(name) => builder.name(name),
            None => builder,
        };
        if self.is_prepared {
            return builder.inherit_enable_state();
        }
        let builder = match self.mac {
            Some(mac) => builder.mac_addr(mac),
            None => builder,
        };
        builder.enable(true)
    }
}

/// A virtual network adapter on the host.
///
/// The host sees a usual network adapter. The data that the host sends to it goes
/// to [`Adapter::receive`], and the data from [`Adapter::send`] goes to the host.
///
/// Different threads can receive, send and stop at the same time.
pub struct Adapter {
    device: SyncDevice,
    stop: InterruptEvent,
    stopped: AtomicBool,
}

impl Adapter {
    /// Opens an adapter. It makes a new adapter if the name does not exist.
    ///
    /// This operation usually needs administrator rights.
    ///
    /// - `config`: the properties of the adapter.
    pub fn open(config: &AdapterConfig) -> io::Result<Self> {
        let device = platform::open(config)
            .and_then(|device| add_addresses(device, config))
            .and_then(|device| add_routes(device, config))
            .map_err(|error| {
                let name = config.name.as_deref().unwrap_or("(no name)");
                let hint = platform::hint(config.layer);
                let text = format!("cannot open the network adapter {name}: {error}. {hint}.");
                io::Error::new(error.kind(), text)
            })?;
        Ok(Self { device, stop: InterruptEvent::new()?, stopped: AtomicBool::new(false) })
    }

    /// Returns the name of the adapter on the host.
    pub fn name(&self) -> io::Result<String> {
        self.device.name()
    }

    /// Returns the Ethernet address of the host on this network. An adapter that moves IP
    /// packets has none.
    pub fn mac(&self) -> io::Result<[u8; 6]> {
        self.device.mac_address()
    }

    /// Returns the maximum length of an IP packet, in bytes.
    pub fn mtu(&self) -> io::Result<u16> {
        self.device.mtu()
    }

    /// Tells the host that it can find a network through this adapter.
    ///
    /// - `address`: the address of the network.
    /// - `prefix`: the prefix length of the network.
    pub fn add_route(&self, address: Ipv4Addr, prefix: u8) -> io::Result<()> {
        add_route(&self.device, address, prefix)
    }

    /// Waits for data from the host. It returns the length of the data, or `None`
    /// after [`Adapter::stop`].
    ///
    /// - `buffer`: the area for one packet or frame. It must have space for the MTU,
    ///   and for 18 more bytes if the adapter moves Ethernet frames.
    pub fn receive(&self, buffer: &mut [u8]) -> io::Result<Option<usize>> {
        while !self.stopped.load(Ordering::Acquire) {
            // Under load, data is usually available. Thus do not wait first, because
            // that is one more call to the host for each packet.
            match platform::try_receive(&self.device, buffer) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                // Windows refuses data that is longer than the buffer. An adapter
                // discards such data.
                Err(error) if error.kind() == io::ErrorKind::InvalidInput => continue,
                result => return result.map(Some),
            }
            match self.device.wait_readable_intr(&self.stop) {
                // A signal to the process also has this result.
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                result => result?,
            }
        }
        Ok(None)
    }

    /// Sends one packet or frame to the host. It waits while the queue of the host is
    /// full.
    ///
    /// - `data`: the packet or the frame.
    pub fn send(&self, data: &[u8]) -> io::Result<()> {
        let sent = match platform::try_send(&self.device, data) {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                self.device.send_intr(data, &self.stop)?
            }
            result => result?,
        };
        if sent == data.len() { Ok(()) } else { Err(io::ErrorKind::WriteZero.into()) }
    }

    /// Stops the adapter. Each call of [`Adapter::receive`] then returns `None`, also
    /// a call that waits for data.
    pub fn stop(&self) -> io::Result<()> {
        self.stopped.store(true, Ordering::Release);
        self.stop.trigger()
    }
}

/// Gives the host its addresses on the network of a device.
///
/// - `device`: the device.
/// - `config`: the properties of the adapter.
fn add_addresses(device: SyncDevice, config: &AdapterConfig) -> io::Result<SyncDevice> {
    if config.is_prepared {
        return Ok(device);
    }
    let mut addresses = config.addresses.as_slice();
    if let (Some(peer), Some((&(IpAddr::V4(address), prefix), others))) =
        (config.peer, addresses.split_first())
    {
        platform::connect_peer(&device, address, prefix, peer)?;
        addresses = others;
    }
    for &(address, prefix) in addresses {
        match address {
            IpAddr::V4(address) => device.add_address_v4(address, prefix)?,
            IpAddr::V6(address) => device.add_address_v6(address, prefix)?,
        }
    }
    Ok(device)
}

/// Tells the host which networks it can find through a device.
///
/// - `device`: the device.
/// - `config`: the properties of the adapter.
fn add_routes(device: SyncDevice, config: &AdapterConfig) -> io::Result<SyncDevice> {
    if !config.is_prepared {
        for &(address, prefix) in &config.routes {
            add_route(&device, address, prefix)?;
        }
    }
    Ok(device)
}

/// Tells the host that it can find a network through a device.
///
/// - `device`: the device.
/// - `address`: the address of the network.
/// - `prefix`: the prefix length of the network.
fn add_route(device: &SyncDevice, address: Ipv4Addr, prefix: u8) -> io::Result<()> {
    let route = Route::new(address.into(), prefix).with_if_index(device.if_index()?);
    match RouteManager::new()?.add(&route) {
        // An adapter that stays on the host can have the route already.
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        result => result.map_err(|error| {
            let text = format!("cannot make a route to {address}/{prefix}: {error}");
            io::Error::new(error.kind(), text)
        }),
    }
}
