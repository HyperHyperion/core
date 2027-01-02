// SPDX-License-Identifier: QPL-1.0

//! The network devices, without their control units.

pub mod block;
pub mod ethernet;
mod inbox;
pub mod osa;
pub mod station;

use std::io;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};

pub use hh_host::link::{
    HEADER_SIZE, LONGEST_MESSAGE, Link, LinkConfig, LinkServer, LinkUser, Message,
};
pub use hh_host::network::{Adapter, AdapterConfig, Layer};
pub use hh_host::pair::{Pair, resolve};
pub use inbox::Inbox;

/// The largest number of bytes that an adapter of the host supplies at a time.
const LONGEST_PACKET: usize = 0x1_0000;

/// An adapter of the host, and the thread that gets its data.
pub struct HostNetwork {
    adapter: Arc<Adapter>,
    name: String,
    /// The last error that occurred when the thread received data.
    error: Arc<Mutex<Option<io::Error>>>,
    thread: Option<JoinHandle<()>>,
}

impl HostNetwork {
    /// Opens an adapter.
    ///
    /// - `config`: the properties of the adapter.
    /// - `on_data`: the thread calls this function for each packet or frame from the host. The
    ///   function can send an answer through the adapter.
    pub fn open(
        config: &AdapterConfig,
        mut on_data: impl FnMut(&Adapter, &[u8]) + Send + 'static,
    ) -> io::Result<Self> {
        let adapter = Arc::new(Adapter::open(config)?);
        let name = adapter.name()?;
        let error = Arc::<Mutex<Option<io::Error>>>::default();
        let thread = thread::Builder::new().name(format!("network {name}")).spawn({
            let (adapter, error) = (Arc::clone(&adapter), Arc::clone(&error));
            move || {
                let mut buffer = vec![0; LONGEST_PACKET];
                loop {
                    match adapter.receive(&mut buffer) {
                        Ok(Some(length)) => on_data(&adapter, &buffer[..length]),
                        Ok(None) => break,
                        Err(problem) => {
                            let mut error = error.lock().unwrap_or_else(PoisonError::into_inner);
                            *error = Some(problem);
                            break;
                        }
                    }
                }
            }
        })?;
        Ok(Self { adapter, name, error, thread: Some(thread) })
    }

    /// Returns the name of the adapter on the host.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the Ethernet address of the host on this network. An adapter that moves IP
    /// packets has none.
    pub fn mac(&self) -> io::Result<[u8; 6]> {
        self.adapter.mac()
    }

    /// Returns the maximum length of an IP packet, in bytes.
    pub fn mtu(&self) -> io::Result<u16> {
        self.adapter.mtu()
    }

    /// Tells the host that it can find a network through this adapter.
    ///
    /// - `address`: the address of the network.
    /// - `prefix`: the prefix length of the network.
    pub fn add_route(&self, address: Ipv4Addr, prefix: u8) -> io::Result<()> {
        self.adapter.add_route(address, prefix)
    }

    /// Returns the error that ended the thread. The device then gets no more data.
    pub fn error(&self) -> Option<String> {
        self.error.lock().unwrap_or_else(PoisonError::into_inner).as_ref().map(io::Error::to_string)
    }

    /// Sends one packet or frame to the host.
    ///
    /// - `data`: the packet or the frame.
    pub fn send(&self, data: &[u8]) -> io::Result<()> {
        self.adapter.send(data)
    }
}

impl Drop for HostNetwork {
    /// Stops the thread and closes the adapter.
    fn drop(&mut self) {
        if self.adapter.stop().is_ok()
            && let Some(thread) = self.thread.take()
        {
            // A panic of the thread is not important now.
            let _ = thread.join();
        }
    }
}
