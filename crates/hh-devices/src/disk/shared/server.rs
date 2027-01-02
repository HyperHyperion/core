// SPDX-License-Identifier: QPL-1.0
// SHARED.C     (c)Copyright Greg Smith, 2002-2012
// SHARED.H     (c)Copyright Greg Smith, 2002-2012
// Shared device support           (c)Copyright Greg Smith, 2002-2009
// Translated to Rust from shared.c and shared.h, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The server that gives the disks of this emulator to other emulators.

use std::collections::BTreeMap;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::thread;
use std::time::Duration;

use hh_host::acceptor::{Acceptor, Stream};

use super::super::block::{BlockDisk, BlockImage};
use super::super::header::{BLOCK_LENGTH, GROUP_BLOCKS};
use super::super::track::used_length;
use super::super::{Access, Changes, Disk, DiskError, Geometry, SerialNumber, TrackStore};
use super::protocol::{Connection, Header, RELEASE, Side, VERSION, query, request, response, word};
use super::{SharedDisk, SharedStore, UserId};

/// The longest time to wait for the first request of a client.
const FIRST_LIMIT: Duration = Duration::from_secs(10);
/// The time after which the server disconnects a client that sends no requests. The client
/// connects again when it needs the disk.
const IDLE_LIMIT: Duration = Duration::from_secs(120);
/// The largest number of clients, for all disks.
const MOST_CONNECTIONS: usize = 512;
/// The client does not wait if a different system has the disk.
const NO_WAIT: u8 = 0x80;
/// The levels of the compression in a request.
const LEVEL_MASK: u8 = 0x0F;
/// The status of a device that found an error: channel end, device end and unit check.
const FAILED: u8 = 0x0E;
/// The status of a device without an error: channel end and device end.
const COMPLETE: u8 = 0x0C;
/// The number of sense bytes.
const SENSE_LENGTH: usize = 32;
/// The number of bytes in the blocks that a client reads together.
const GROUP_LENGTH: usize = GROUP_BLOCKS as usize * BLOCK_LENGTH;

/// The data that tell a client the properties of a disk.
#[derive(Clone, Debug)]
pub struct DiskDescription {
    /// The answer to the command `SENSE ID`.
    pub identifier: Vec<u8>,
    /// The answer to the command `READ DEVICE CHARACTERISTICS`.
    pub characteristics: Vec<u8>,
    /// The serial number.
    pub serial: SerialNumber,
    /// The type and the model of the control unit.
    pub control_unit: (u16, u8),
    /// What the programs can do with the disk.
    pub access: Access,
    /// The number of blocks, and the number of blocks in a group of the disk image. It is `None`
    /// if the disk has tracks.
    pub blocks: Option<(u32, u32)>,
}

/// A disk that the clients can use.
struct Share {
    /// The disk. It does not exist anymore if the emulator removed the device.
    disk: Weak<SharedDisk>,
    /// The properties of the store that do not change.
    template: Arc<Template>,
}

/// The properties that all users of a disk have.
struct Template {
    description: DiskDescription,
    geometry: Geometry,
}

/// A client.
struct Client {
    disk: Weak<SharedDisk>,
    id: UserId,
    stream: Weak<dyn Stream>,
}

/// The disks and the clients.
#[derive(Default)]
struct Registry {
    /// The disks. The key is the channel subsystem and the device number.
    shares: BTreeMap<(u8, u16), Share>,
    clients: Vec<Client>,
}

/// Gives the disks of this emulator to other emulators.
#[derive(Default)]
pub struct DiskServer {
    registry: Arc<Mutex<Registry>>,
    acceptor: Mutex<Option<Acceptor>>,
}

/// Locks data that more than one thread uses.
///
/// - `data`: the data.
fn lock<T>(data: &Mutex<T>) -> MutexGuard<'_, T> {
    data.lock().unwrap_or_else(PoisonError::into_inner)
}

impl DiskServer {
    /// Adds a disk. The clients can use it until the result drops.
    ///
    /// - `set`, `number`: the channel subsystem and the device number.
    /// - `store`: the disk image.
    /// - `description`: the properties of the disk.
    pub fn share(
        &self,
        set: u8,
        number: u16,
        store: Box<dyn TrackStore>,
        description: DiskDescription,
    ) -> Box<dyn TrackStore> {
        let store = SharedDisk::share(store);
        let template = Arc::new(Template { description, geometry: store.geometry });
        let share = Share { disk: Arc::downgrade(&store.disk), template };
        lock(&self.registry).shares.insert((set, number), share);
        Box::new(store)
    }

    /// Opens an address for the clients. An old address closes.
    ///
    /// - `address`: see [`Acceptor::bind`].
    pub fn open(&self, address: &str) -> io::Result<Option<u16>> {
        self.close();
        let registry = Arc::clone(&self.registry);
        let acceptor = Acceptor::bind(address, move |stream| {
            let registry = Arc::clone(&registry);
            // If the host has no more threads, the client loses its connection.
            let _ = thread::Builder::new().name("shared disk".to_owned()).spawn(move || {
                // The errors are the end of the connection.
                let _ = Session::open(&registry, Arc::clone(&stream)).and_then(Session::serve);
                stream.close();
            });
        })?;
        let port = acceptor.port();
        *lock(&self.acceptor) = Some(acceptor);
        Ok(port)
    }

    /// Closes the address, and disconnects the clients.
    pub fn close(&self) {
        drop(lock(&self.acceptor).take());
        for client in std::mem::take(&mut lock(&self.registry).clients) {
            if let Some(stream) = client.stream.upgrade() {
                stream.close();
            }
            // The thread of the client possibly waits for the disk.
            if let Some(disk) = client.disk.upgrade() {
                disk.dismiss(client.id);
            }
        }
    }
}

impl Drop for DiskServer {
    fn drop(&mut self) {
        self.close();
    }
}

/// The disk of a client.
enum Medium {
    Tracks(Disk),
    Blocks(BlockDisk),
}

impl Medium {
    /// Reads a track or a group of blocks.
    ///
    /// - `number`: the number of the track or of the group.
    fn read(&mut self, number: u32) -> Result<Vec<u8>, DiskError> {
        match self {
            Self::Tracks(disk) => {
                let heads = disk.geometry().heads;
                disk.select(number / heads, number % heads)?;
                let track = disk.track();
                Ok(track[..used_length(track)].to_vec())
            }
            Self::Blocks(disk) => {
                let first = number.checked_mul(GROUP_BLOCKS).ok_or(DiskError::NoTrack)?;
                let end = first.saturating_add(GROUP_BLOCKS).min(disk.blocks());
                let mut data = Vec::with_capacity(GROUP_LENGTH);
                let mut block = first;
                loop {
                    let part = disk.read(block, end.saturating_sub(block))?;
                    data.extend_from_slice(part);
                    block += (part.len() / BLOCK_LENGTH) as u32;
                    if block >= end {
                        break;
                    }
                }
                data.resize(GROUP_LENGTH, 0);
                Ok(data)
            }
        }
    }

    /// Changes a part of a track or of a group of blocks.
    ///
    /// - `number`: the number of the track or of the group.
    /// - `offset`: the position of the data.
    /// - `data`: the data.
    fn write(&mut self, number: u32, offset: usize, mut data: &[u8]) -> Result<(), DiskError> {
        match self {
            Self::Tracks(disk) => {
                let heads = disk.geometry().heads;
                disk.select(number / heads, number % heads)?;
                disk.change(offset..offset + data.len())?.copy_from_slice(data);
                disk.flush()
            }
            Self::Blocks(disk) => {
                if offset + data.len() > GROUP_LENGTH {
                    return Err(DiskError::InvalidTrack);
                }
                let first = number.checked_mul(GROUP_BLOCKS).ok_or(DiskError::NoTrack)?;
                let (mut block, mut skip) =
                    (first + (offset / BLOCK_LENGTH) as u32, offset % BLOCK_LENGTH);
                while !data.is_empty() {
                    let count = (skip + data.len()).div_ceil(BLOCK_LENGTH) as u32;
                    let part = disk.change(block, count)?;
                    block += (part.len() / BLOCK_LENGTH) as u32;
                    let part = &mut part[std::mem::take(&mut skip)..];
                    let (now, later) = data.split_at(part.len().min(data.len()));
                    part[..now.len()].copy_from_slice(now);
                    data = later;
                }
                disk.flush()
            }
        }
    }

    /// Returns the disk.
    fn disk(&mut self) -> &mut Disk {
        match self {
            Self::Tracks(disk) => disk,
            Self::Blocks(disk) => disk.disk(),
        }
    }

    /// Changes the numbers of groups in the disk image to the numbers that a client uses.
    ///
    /// - `changes`: the changes.
    fn translate(&self, changes: Changes) -> Changes {
        match (self, changes) {
            (Self::Blocks(disk), Changes::Tracks(groups)) => {
                let translate = |group| group * disk.group_blocks() / GROUP_BLOCKS;
                Changes::Tracks(groups.into_iter().map(translate).collect())
            }
            (_, changes) => changes,
        }
    }
}

/// The work for one client.
struct Session {
    connection: Connection,
    /// The header for the responses.
    header: Header,
    template: Arc<Template>,
    disk: Arc<SharedDisk>,
    medium: Medium,
    sense: [u8; SENSE_LENGTH],
    registry: Arc<Mutex<Registry>>,
}

impl Session {
    /// Reads the first request of a client, and finds the disk.
    ///
    /// - `registry`: the disks and the clients.
    /// - `stream`: the connection.
    fn open(registry: &Arc<Mutex<Registry>>, stream: Arc<dyn Stream>) -> io::Result<Self> {
        let weak = Arc::downgrade(&stream);
        let mut connection = Connection::new(stream, Side::Server)?;
        let (first, data) = connection.receive(Some(FIRST_LIMIT))?;
        let refuse = |connection: &Connection, code, text: &str| {
            let header = Header { code, flag: first.code, ..first };
            let _ = connection.send(header, &[], &[text.as_bytes(), b"\0"].concat());
            io::Error::other(text.to_owned())
        };
        if first.client == 0 && first.code != request::CONNECT {
            return Err(refuse(&connection, response::NOT_CONNECTED, "not a connect request"));
        }
        let mut table = lock(registry);
        let share = table.shares.iter().find(|((_, number), _)| *number == first.device);
        let found =
            share.and_then(|(_, share)| Some((share.disk.upgrade()?, Arc::clone(&share.template))));
        let Some((disk, template)) = found else {
            drop(table);
            return Err(refuse(&connection, response::NO_DEVICE, "device not found"));
        };
        let has_space = table.clients.len() < MOST_CONNECTIONS;
        let id = match disk.join(first.client) {
            Ok(id) if has_space => id,
            result => {
                drop(table);
                if let Ok(id) = result {
                    disk.dismiss(id);
                }
                let (code, text) = match result.map_err(|error| error.kind()) {
                    Err(io::ErrorKind::AlreadyExists) => (response::NO_DEVICE, "already connected"),
                    Err(io::ErrorKind::NotFound) => (response::NO_DEVICE, "device not found"),
                    _ => (response::TOO_MANY, "too many connections"),
                };
                return Err(refuse(&connection, code, text));
            }
        };
        table.clients.push(Client { disk: Arc::downgrade(&disk), id, stream: weak });
        drop(table);

        let DiskDescription { serial, access, blocks, .. } = template.description;
        let store = SharedStore {
            disk: Arc::clone(&disk),
            id,
            geometry: template.geometry,
            serial,
            file_count: 1,
            compression: None,
        };
        let store = Box::new(store);
        let medium = match blocks {
            None => Medium::Tracks(Disk::new(store, access)),
            Some((blocks, group_blocks)) => {
                Medium::Blocks(BlockDisk::new(BlockImage { store, blocks, group_blocks, access }))
            }
        };
        let header = Header { client: id, ..first };
        let sense = [0; SENSE_LENGTH];
        let registry = Arc::clone(registry);
        let mut session = Self { connection, header, template, disk, medium, sense, registry };
        session.answer(Header { client: id, ..first }, &data)?;
        Ok(session)
    }

    /// Does the requests of the client until the connection ends.
    fn serve(mut self) -> io::Result<()> {
        loop {
            // A system that has the disk can wait for its program without a limit.
            let limit = (!self.disk.is_owner(self.header.client)).then_some(IDLE_LIMIT);
            let (header, data) = self.connection.receive(limit)?;
            let is_last = header.code == request::DISCONNECT;
            self.answer(header, &data)?;
            if is_last {
                return Ok(());
            }
        }
    }

    /// Does a request, and sends the response. An error ends the connection.
    ///
    /// - `header`: the header of the request.
    /// - `data`: the data of the request.
    fn answer(&mut self, header: Header, data: &[u8]) -> io::Result<()> {
        let needs_disk = matches!(
            header.code,
            request::END
                | request::SUSPEND
                | request::RESERVE
                | request::RELEASE
                | request::READ
                | request::WRITE
                | request::SENSE
        );
        if needs_disk && !self.disk.is_owner(self.header.client) {
            return self.refuse(header.code, response::NOT_OWNER, "not active on this device");
        }
        match header.code {
            request::CONNECT if header.flag >> 4 != VERSION => {
                self.refuse(header.code, response::WRONG_VERSION, "shared version mismatch")
            }
            request::CONNECT => self.respond(
                response::DONE,
                VERSION << 4 | RELEASE,
                &self.header.client.to_be_bytes(),
            ),
            request::DISCONNECT => self.done(),
            request::START | request::RESUME => self.start(header.flag & NO_WAIT != 0),
            request::END | request::SUSPEND => {
                self.medium.disk().end().map_err(io::Error::other)?;
                self.done()
            }
            request::RESERVE => {
                self.medium.disk().reserve().map_err(io::Error::other)?;
                self.done()
            }
            request::RELEASE => {
                self.medium.disk().release().map_err(io::Error::other)?;
                self.done()
            }
            request::READ => match word(data, 0) {
                None => self.refuse(header.code, response::INVALID, "invalid request"),
                Some(track) => match self.medium.read(track) {
                    Ok(track) => self.respond(response::DONE, 0, &track),
                    Err(error) => self.fail(&error),
                },
            },
            request::WRITE => match (data, word(data, 2)) {
                (&[first, second, _, _, _, _, ref data @ ..], Some(track)) => {
                    let offset = u16::from_be_bytes([first, second]).into();
                    match self.medium.write(track, offset, data) {
                        Ok(()) => self.done(),
                        Err(error) => self.fail(&error),
                    }
                }
                _ => self.refuse(header.code, response::INVALID, "invalid request"),
            },
            request::SENSE => {
                let sense = std::mem::take(&mut self.sense);
                self.respond(response::DONE, COMPLETE, &sense)
            }
            request::QUERY => match self.property(header.flag) {
                Some(data) => self.respond(response::DONE, 0, &data),
                None => self.refuse(header.code, response::INVALID, "invalid query request"),
            },
            request::COMPRESS => {
                let level = header.flag & LEVEL_MASK;
                let level = if level > 9 { 0 } else { level };
                self.respond(response::DONE, 0, &u16::from(level).to_be_bytes())?;
                self.connection.level = Some(level.into()).filter(|level| *level != 0);
                Ok(())
            }
            _ => self.refuse(header.code, response::INVALID, "invalid request"),
        }
    }

    /// Gives the disk to the client, and tells it which tracks other systems changed.
    ///
    /// - `is_impatient`: the client does not wait for the disk.
    fn start(&mut self, is_impatient: bool) -> io::Result<()> {
        if is_impatient && !self.disk.is_available(self.header.client) {
            return self.respond(response::BUSY, 0, &[]);
        }
        let changes = self.medium.disk().begin().map_err(io::Error::other)?;
        match self.medium.translate(changes) {
            Changes::Tracks(tracks) if tracks.is_empty() => self.done(),
            Changes::Tracks(tracks) => {
                let data: Vec<_> = tracks.iter().flat_map(|track| track.to_be_bytes()).collect();
                self.respond(response::CHANGED, 0, &data)
            }
            Changes::All => self.respond(response::CHANGED, 0, &[]),
        }
    }

    /// Returns a property of the disk. It is `None` if the disk does not have the property.
    ///
    /// - `code`: see [`query`].
    fn property(&self, code: u8) -> Option<Vec<u8>> {
        let Template { description, geometry } = &*self.template;
        let number = |number: u32| number.to_be_bytes().to_vec();
        let (tracks, blocks) = (geometry.cylinders * geometry.heads, description.blocks);
        Some(match code {
            query::CHARACTERISTICS => description.characteristics.clone(),
            query::IDENTIFIER => description.identifier.clone(),
            query::SERIAL => description.serial.to_vec(),
            query::CONTROL_UNIT => {
                let (unit_type, model) = description.control_unit;
                let [low, high] = unit_type.to_le_bytes();
                vec![low, high, model, 0]
            }
            query::USED => number(blocks.map_or(tracks, |(blocks, _)| blocks)),
            query::CYLINDERS if blocks.is_none() => number(geometry.cylinders),
            // A client sees only the part of the file with the disk.
            query::FIRST_BLOCK => blocks.map(|_| number(0))?,
            query::BLOCKS => number(blocks?.0),
            query::BLOCK_LENGTH => blocks.map(|_| number(BLOCK_LENGTH as u32))?,
            _ => return None,
        })
    }

    /// Keeps the sense data for an error, and tells the client about it.
    ///
    /// - `error`: the error.
    fn fail(&mut self, error: &DiskError) -> io::Result<()> {
        /// The first sense byte: the device cannot do the function.
        const EQUIPMENT_CHECK: u8 = 0x10;
        /// The second sense byte: the disk is read-only.
        const WRITE_INHIBITED: u8 = 0x02;
        self.sense[0] = EQUIPMENT_CHECK;
        self.sense[1] = if matches!(error, DiskError::ReadOnly) { WRITE_INHIBITED } else { 0 };
        self.respond(response::TRACK_ERROR, FAILED, &[])
    }

    /// Sends the usual response without data.
    fn done(&self) -> io::Result<()> {
        self.respond(response::DONE, 0, &[])
    }

    /// Sends a response.
    ///
    /// - `code`: see [`response`].
    /// - `flag`: the status.
    /// - `data`: the data.
    fn respond(&self, code: u8, flag: u8, data: &[u8]) -> io::Result<()> {
        self.connection.send(Header { code, flag, ..self.header }, &[], data)
    }

    /// Tells the client that a request is not possible.
    ///
    /// - `request`: the code of the request.
    /// - `code`: see [`response`].
    /// - `text`: the reason, in the words of Hyperion.
    fn refuse(&self, request: u8, code: u8, text: &str) -> io::Result<()> {
        self.respond(code, request, &[text.as_bytes(), b"\0"].concat())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let id = self.header.client;
        let is_other = |client: &Client| {
            client.id != id || !Weak::ptr_eq(&client.disk, &Arc::downgrade(&self.disk))
        };
        lock(&self.registry).clients.retain(is_other);
    }
}
