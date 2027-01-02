// SPDX-License-Identifier: QPL-1.0
// SHARED.C     (c)Copyright Greg Smith, 2002-2012
// SHARED.H     (c)Copyright Greg Smith, 2002-2012
// Shared device support           (c)Copyright Greg Smith, 2002-2009
// Translated to Rust from shared.c and shared.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The disk of a different emulator.

use std::io;
use std::net::IpAddr;
use std::ops::Range;
use std::thread;
use std::time::Duration;

use hh_host::acceptor::call_within;
use hh_host::pair::resolve;

use super::super::block::{GROUPS_IN_CYLINDER, geometry};
use super::super::header::{BLOCK_LENGTH, GROUP_BLOCKS, random_serial};
use super::super::model::DiskType;
use super::super::track::{HOME_LENGTH, home_address};
use super::super::{Changes, Geometry, SerialNumber, TrackStore, invalid};
use super::protocol::{Connection, Header, RELEASE, Side, VERSION, query, request, response, word};

/// The port of a server, if the configuration does not have it.
pub const DEFAULT_PORT: u16 = 3990;
/// The longest time to wait until the server accepts the connection.
const CALL_LIMIT: Duration = Duration::from_secs(3);
/// The longest time to wait for the description of the disk.
const QUERY_LIMIT: Duration = Duration::from_secs(10);
/// The number of attempts to start a channel program after the connection ended.
const ATTEMPTS: u32 = 10;
/// The time between two attempts.
const INTERVAL: Duration = Duration::from_secs(1);

/// The address of a disk of a different emulator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteAddress {
    /// The name or the address of the computer.
    pub host: String,
    /// The TCP port of the server.
    pub port: u16,
    /// The device number of the disk on the server.
    pub device: u16,
}

impl RemoteAddress {
    /// Reads an address, such as `host:3990:0190`. The port and the device number can be absent.
    /// A text without a colon is only an address if it is `localhost` or the number of a
    /// computer, because it can also be the name of a file.
    ///
    /// - `text`: the text.
    /// - `device`: the device number on this side. It is the usual one on the server.
    pub fn parse(text: &str, device: u16) -> Option<Self> {
        let mut parts = text.split(':');
        let (host, port, number) = (parts.next()?, parts.next(), parts.next());
        let is_address = port.is_some() || host == "localhost" || host.parse::<IpAddr>().is_ok();
        if !is_address || host.is_empty() || host.contains(['/', '\\']) || parts.next().is_some() {
            return None;
        }
        let port = port.filter(|port| !port.is_empty());
        let number = number.filter(|number| !number.is_empty());
        Some(Self {
            host: host.to_owned(),
            port: port.map_or(Some(DEFAULT_PORT), |port| port.parse().ok())?,
            device: number.map_or(Some(device), |number| {
                u16::from_str_radix(number, 16).ok().filter(|_| number.len() <= 4)
            })?,
        })
    }
}

/// The properties of a disk of a different emulator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteDisk {
    /// The disk has tracks.
    Tracks {
        /// The number of the device type, such as hexadecimal 3390.
        device_type: u16,
        /// The number of cylinders.
        cylinders: u32,
        /// The number of tracks in a cylinder.
        heads: u32,
        /// The type and the model of the control unit, if the server knows them.
        control_unit: Option<(u16, u8)>,
    },
    /// The disk has this number of blocks.
    Blocks(u32),
}

impl RemoteDisk {
    /// Returns the dimensions of the disk.
    fn geometry(&self) -> io::Result<Geometry> {
        match *self {
            Self::Blocks(blocks) => Ok(geometry(blocks, GROUP_BLOCKS)),
            Self::Tracks { device_type, cylinders, heads, .. } => {
                let disk_type = DiskType::with_cylinders(device_type, cylinders)
                    .filter(|disk_type| u32::from(disk_type.family.heads) == heads)
                    .filter(|_| cylinders != 0)
                    .ok_or_else(|| invalid("the type of the disk does not exist"))?;
                let track_size = disk_type.family.track_size();
                Ok(Geometry { cylinders, heads, track_size })
            }
        }
    }
}

/// A disk of a different emulator, as a disk image.
pub struct RemoteStore {
    address: RemoteAddress,
    has_blocks: bool,
    /// See [`Connection::level`].
    level: Option<u32>,
    properties: RemoteDisk,
    geometry: Geometry,
    serial: SerialNumber,
    /// It is `None` after an error of the host.
    connection: Option<Connection>,
    /// The number that the server gave to this client.
    client: u16,
    /// The server gave the disk to this system.
    is_active: bool,
    is_reserved: bool,
    /// The connection ended while the disk was reserved. A different system can have changed it.
    has_lost_reservation: bool,
}

impl RemoteStore {
    /// Connects to a server.
    ///
    /// - `address`: the address of the disk.
    /// - `has_blocks`: the disk has blocks, and not tracks.
    /// - `level`: the level of the compression for the data, from 1 to 9. If it is `None`, the
    ///   data are not compressed.
    pub fn open(address: RemoteAddress, has_blocks: bool, level: Option<u32>) -> io::Result<Self> {
        let mut store = Self {
            address,
            has_blocks,
            level,
            properties: RemoteDisk::Blocks(0),
            geometry: geometry(0, GROUP_BLOCKS),
            serial: Default::default(),
            connection: None,
            client: 0,
            is_active: false,
            is_reserved: false,
            has_lost_reservation: false,
        };
        let has_details = store.connect()?;
        (store.properties, store.serial) = store.describe(has_details)?;
        store.geometry = store.properties.geometry()?;
        Ok(store)
    }

    /// Returns the properties of the disk.
    pub fn properties(&self) -> RemoteDisk {
        self.properties
    }

    /// Connects to the server. The result is true if the server knows the serial number and the
    /// control unit.
    fn connect(&mut self) -> io::Result<bool> {
        let server = resolve(&self.address.host, self.address.port)?;
        self.connection = Some(Connection::new(call_within(server, CALL_LIMIT)?, Side::Client)?);
        self.client = 0;
        let (header, data) =
            self.exchange(request::CONNECT, VERSION << 4 | RELEASE, &[], &[], Some(QUERY_LIMIT))?;
        if header.flag >> 4 != VERSION {
            self.connection = None;
            return Err(invalid("the server has a different version"));
        }
        self.client = *data
            .first_chunk()
            .map(|bytes| u16::from_be_bytes(*bytes))
            .get_or_insert(header.client);
        if let Some(level) = self.level {
            let (_, data) =
                self.exchange(request::COMPRESS, level as u8, &[], &[], Some(QUERY_LIMIT))?;
            // The server can decline.
            let is_accepted = data.iter().any(|byte| *byte != 0);
            if let Some(connection) = &mut self.connection {
                connection.level = is_accepted.then_some(level);
            }
        }
        Ok(header.flag & 0x0F >= RELEASE)
    }

    /// Gets the properties of the disk from the server.
    ///
    /// - `has_details`: the server knows the serial number and the control unit.
    fn describe(&mut self, has_details: bool) -> io::Result<(RemoteDisk, SerialNumber)> {
        let incorrect = || invalid("the server does not describe the disk correctly");
        let serial = if has_details {
            *self.query(query::SERIAL)?.first_chunk().ok_or_else(incorrect)?
        } else {
            random_serial()
        };
        if self.has_blocks {
            let [first, blocks, length] = [query::FIRST_BLOCK, query::BLOCKS, query::BLOCK_LENGTH]
                .map(|code| {
                    let data = self.query(code)?;
                    word(&data, 0).ok_or_else(incorrect)
                });
            // Hyperion already adds the position of the first block.
            let _ = first?;
            if length? as usize != BLOCK_LENGTH {
                return Err(invalid("the disk of the server does not have blocks of 512 bytes"));
            }
            let blocks = Some(blocks?).filter(|blocks| *blocks != 0).ok_or_else(incorrect)?;
            return Ok((RemoteDisk::Blocks(blocks), serial));
        }
        let cylinders = word(&self.query(query::CYLINDERS)?, 0).ok_or_else(incorrect)?;
        let characteristics = self.query(query::CHARACTERISTICS)?;
        let half = |start: usize| {
            let bytes = characteristics.get(start..).and_then(<[u8]>::first_chunk);
            bytes.map(|bytes| u16::from_be_bytes(*bytes)).ok_or_else(incorrect)
        };
        let control_unit = if has_details {
            // The program of the server puts this number in the sequence of an Intel processor.
            let data = self.query(query::CONTROL_UNIT)?;
            let &[low, high, model] = data.first_chunk().ok_or_else(incorrect)?;
            Some((u16::from_le_bytes([low, high]), model))
        } else {
            None
        };
        let (device_type, heads) = (half(3)?, half(14)?.into());
        Ok((RemoteDisk::Tracks { device_type, cylinders, heads, control_unit }, serial))
    }

    /// Gets a property of the disk.
    ///
    /// - `code`: see [`query`].
    fn query(&mut self, code: u8) -> io::Result<Vec<u8>> {
        Ok(self.exchange(request::QUERY, code, &[], &[], Some(QUERY_LIMIT))?.1)
    }

    /// Sends a request, and returns the response. After an error of the host, there is no
    /// connection.
    ///
    /// - `code`: the code of the request.
    /// - `flag`: its parameter.
    /// - `parameters`, `data`: the data of the request.
    /// - `limit`: the longest time to wait for the response.
    fn exchange(
        &mut self,
        code: u8,
        flag: u8,
        parameters: &[u8],
        data: &[u8],
        limit: Option<Duration>,
    ) -> io::Result<(Header, Vec<u8>)> {
        let connection = self.connection.as_mut().ok_or(io::ErrorKind::NotConnected)?;
        let header = Header { code, flag, device: self.address.device, client: self.client };
        let result =
            connection.send(header, parameters, data).and_then(|()| connection.receive(limit));
        let (header, data) = result.inspect_err(|_| {
            self.connection = None;
            self.is_active = false;
            self.has_lost_reservation |= std::mem::take(&mut self.is_reserved);
        })?;
        if header.code & response::ERROR != 0 {
            let text = String::from_utf8_lossy(&data);
            let text = text.trim_end_matches('\0');
            return Err(io::Error::other(format!("the server answered: {text}")));
        }
        Ok((header, data))
    }

    /// Sends a request about a track. It is only possible during a channel program.
    ///
    /// - `code`: the code of the request.
    /// - `parameters`, `data`: the data of the request.
    fn use_track(&mut self, code: u8, parameters: &[u8], data: &[u8]) -> io::Result<Vec<u8>> {
        if !self.is_active {
            return Err(io::Error::new(io::ErrorKind::NotConnected, "the server is not connected"));
        }
        let (header, data) = self.exchange(code, 0, parameters, data, None)?;
        if header.code & response::TRACK_ERROR != 0 {
            // The server keeps the sense data until a client reads them.
            self.exchange(request::SENSE, 0, &[], &[], None)?;
            return Err(io::Error::other("the server cannot use this track"));
        }
        Ok(data)
    }

    /// Connects again after the connection ended, and examines if the disk is the same.
    fn reconnect(&mut self) -> io::Result<()> {
        let has_details = self.connect()?;
        if self.describe(has_details)?.0 != self.properties {
            self.connection = None;
            return Err(invalid("the server now has a different disk"));
        }
        Ok(())
    }

    /// Returns the number of bytes before the data that the server knows. The server does not
    /// have the home address of a group of blocks.
    fn offset(&self) -> usize {
        if self.has_blocks { HOME_LENGTH } else { 0 }
    }
}

impl TrackStore for RemoteStore {
    fn geometry(&self) -> Geometry {
        self.geometry
    }

    fn serial(&self) -> SerialNumber {
        self.serial
    }

    fn file_count(&self) -> usize {
        1
    }

    fn read(&mut self, track: u32, image: &mut [u8]) -> io::Result<()> {
        let data = self.use_track(request::READ, &track.to_be_bytes(), &[])?;
        let start = self.offset();
        let target = image
            .get_mut(start..start + data.len())
            .ok_or_else(|| invalid("the track of the server is too long"))?;
        target.copy_from_slice(&data);
        image[start + data.len()..].fill(0);
        if self.has_blocks {
            let home = home_address(track / GROUPS_IN_CYLINDER, track % GROUPS_IN_CYLINDER);
            image[..start].copy_from_slice(&home);
        } else {
            // In a compressed file, this byte contains the compression method.
            image[0] = 0;
        }
        Ok(())
    }

    fn write(&mut self, track: u32, image: &[u8], changed: Range<usize>) -> io::Result<()> {
        let mut parameters = [0; 6];
        let start = changed.start - self.offset();
        parameters[..2].copy_from_slice(&(start as u16).to_be_bytes());
        parameters[2..].copy_from_slice(&track.to_be_bytes());
        self.use_track(request::WRITE, &parameters, &image[changed]).map(drop)
    }

    /// Gets the disk from the server. If the connection ended, the function connects again.
    fn begin(&mut self) -> io::Result<Changes> {
        let mut attempt = 0;
        loop {
            if std::mem::take(&mut self.has_lost_reservation) {
                return Err(io::Error::other("the connection ended while the disk was reserved"));
            }
            attempt += 1;
            let is_new = self.connection.is_none();
            let result = if is_new { self.reconnect() } else { Ok(()) };
            let result = result.and_then(|()| self.exchange(request::START, 0, &[], &[], None));
            let error = match result {
                Ok((header, data)) => {
                    self.is_active = true;
                    return Ok(match header.code & response::CHANGED {
                        _ if is_new => Changes::All,
                        0 => Changes::default(),
                        _ if data.is_empty() => Changes::All,
                        _ => Changes::Tracks(
                            (0..data.len()).step_by(4).filter_map(|at| word(&data, at)).collect(),
                        ),
                    });
                }
                Err(error) => error,
            };
            if self.connection.is_some() || attempt == ATTEMPTS {
                return Err(error);
            }
            // The server ends a connection without requests. Thus the first attempt is immediate.
            if is_new {
                thread::sleep(INTERVAL);
            }
        }
    }

    fn end(&mut self) -> io::Result<()> {
        if !std::mem::take(&mut self.is_active) {
            return Ok(());
        }
        self.exchange(request::END, 0, &[], &[], None).map(drop)
    }

    fn reserve(&mut self) -> io::Result<()> {
        self.exchange(request::RESERVE, 0, &[], &[], None)?;
        self.is_reserved = true;
        Ok(())
    }

    fn release(&mut self) -> io::Result<()> {
        if !self.is_reserved {
            return Ok(());
        }
        // The server accepts this request only during a channel program.
        let must_start = !self.is_active;
        if must_start {
            self.begin()?;
        }
        self.exchange(request::RELEASE, 0, &[], &[], None)?;
        self.is_reserved = false;
        if must_start { self.end() } else { Ok(()) }
    }
}

impl Drop for RemoteStore {
    fn drop(&mut self) {
        // The server also finds the end of the connection.
        let _ = self.exchange(request::DISCONNECT, 0, &[], &[], Some(CALL_LIMIT));
        if let Some(connection) = &self.connection {
            connection.stream().close();
        }
    }
}
