// SPDX-License-Identifier: QPL-1.0

//! Tests of the disks that more than one emulator uses.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use super::super::block::{BlockDisk, BlockImage, BlockModel, Part};
use super::super::create::NewBlockDisk;
use super::super::tests::TestDirectory;
use super::super::{Access, Disk, DiskError, open};
use super::*;

/// The device number of the disk on the server.
const DEVICE: u16 = 0x190;
/// The number of blocks of a disk with blocks. The last group is not complete.
const BLOCKS: u32 = 1001;

/// A server and its port.
struct Bench {
    server: DiskServer,
    port: u16,
    directory: TestDirectory,
}

impl Bench {
    /// Starts a server.
    ///
    /// - `name`: a name that no other test uses.
    fn new(name: &str) -> Self {
        let server = DiskServer::default();
        let port = server.open("127.0.0.1:0").unwrap().unwrap();
        Self { server, port, directory: TestDirectory::new(name) }
    }

    /// Gives a disk to the server.
    ///
    /// - `store`: the disk image.
    /// - `access`: what the programs can do with the disk.
    /// - `blocks`: see [`DiskDescription::blocks`].
    fn share(
        &self,
        store: Box<dyn TrackStore>,
        access: Access,
        blocks: Option<(u32, u32)>,
    ) -> Box<dyn TrackStore> {
        let heads = store.geometry().heads as u8;
        let mut characteristics = vec![0; 64];
        characteristics[3..5].copy_from_slice(&[0x23, 0x11]);
        characteristics[15] = heads;
        let description = DiskDescription {
            identifier: vec![0xFF],
            characteristics,
            serial: store.serial(),
            control_unit: (0x2841, 7),
            access,
            blocks,
        };
        self.server.share(0, DEVICE, store, description)
    }

    /// Makes a disk with tracks, and gives it to the server.
    ///
    /// - `access`: what the programs can do with the disk.
    fn local(&self, access: Access) -> Disk {
        let path = self.directory.disk();
        Disk::new(self.share(open(&path, None, access).unwrap(), access, None), access)
    }

    /// Returns the address of the disk.
    fn address(&self) -> RemoteAddress {
        RemoteAddress { host: "127.0.0.1".to_owned(), port: self.port, device: DEVICE }
    }

    /// Connects to the disk with tracks.
    ///
    /// - `level`: the level of the compression.
    fn remote(&self, level: Option<u32>) -> Disk {
        let store = RemoteStore::open(self.address(), false, level).unwrap();
        Disk::new(Box::new(store), Access::ReadWrite)
    }
}

/// Changes one byte of a track in a channel program.
///
/// - `disk`: the disk.
/// - `head`: the head.
/// - `value`: the new value.
fn write(disk: &mut Disk, head: u32, value: u8) {
    disk.begin().unwrap();
    disk.select(0, head).unwrap();
    disk.change(13..14).unwrap()[0] = value;
    disk.end().unwrap();
}

/// Reads the byte that [`write`] changes.
///
/// - `disk`, `head`: see [`write`].
fn read(disk: &mut Disk, head: u32) -> u8 {
    disk.begin().unwrap();
    disk.select(0, head).unwrap();
    let value = disk.track()[13];
    disk.end().unwrap();
    value
}

#[test]
fn an_address_has_usual_values() {
    let parse = |text| RemoteAddress::parse(text, 0x200).map(|it| (it.host, it.port, it.device));
    let is = |host: &str, port, device| Some((host.to_owned(), port, device));
    assert_eq!(parse("localhost"), is("localhost", 3990, 0x200));
    assert_eq!(parse("10.0.0.1::0190"), is("10.0.0.1", 3990, 0x190));
    assert_eq!(parse("big-host:4000"), is("big-host", 4000, 0x200));
    for text in ["disk.ckd", "/a:1", "a:b", "C:\\disk", "a:1:x", "a:1:12345", "a:1:2:3", ":1"] {
        assert_eq!(parse(text), None, "{text}");
    }
}

#[test]
fn all_systems_see_the_changes() {
    let bench = Bench::new("share");
    let mut local = bench.local(Access::ReadWrite);
    let mut others = [None, Some(1), Some(9)].map(|level| bench.remote(level));
    assert_eq!(others[0].geometry(), local.geometry());
    assert_eq!(others[0].store().serial(), local.store().serial());
    for head in 0..10 {
        write(&mut local, head, 1);
        assert!(others.iter_mut().all(|other| read(other, head) == 1));
    }
    for (number, value) in (0..3).zip(2..) {
        write(&mut others[number], 5, value);
        assert_eq!(read(&mut local, 5), value);
        assert!(others.iter_mut().all(|other| read(other, 5) == value));
    }
    // The other tracks stay in the cache.
    write(&mut local, 1, 9);
    assert_eq!(others[0].begin().unwrap(), Changes::Tracks(vec![1]));
    others[0].end().unwrap();
    assert!(matches!(others[0].select(2, 0), Err(DiskError::NoTrack)));
}

#[test]
fn only_one_system_has_the_disk() {
    let bench = Bench::new("arbiter");
    let (mut local, mut remote) = (bench.local(Access::ReadWrite), bench.remote(None));
    let counted = 200;
    let add = |disk: &mut Disk| {
        for _ in 0..counted {
            disk.begin().unwrap();
            disk.select(1, 1).unwrap();
            let old: [u8; 4] = *disk.track()[13..].first_chunk().unwrap();
            let new = u32::from_be_bytes(old) + 1;
            disk.change(13..17).unwrap().copy_from_slice(&new.to_be_bytes());
            disk.end().unwrap();
        }
    };
    local.begin().unwrap();
    local.select(1, 1).unwrap();
    local.change(13..17).unwrap().fill(0);
    local.end().unwrap();
    let mut third = bench.remote(Some(3));
    thread::scope(|scope| {
        scope.spawn(|| add(&mut local));
        scope.spawn(|| add(&mut remote));
        scope.spawn(|| add(&mut third));
    });
    local.begin().unwrap();
    local.select(1, 1).unwrap();
    assert_eq!(local.track()[13..17], (3 * counted as u32).to_be_bytes());
}

#[test]
fn a_reserved_disk_stays_with_its_system() {
    let bench = Bench::new("reserve");
    let (mut local, mut remote) = (bench.local(Access::ReadWrite), bench.remote(None));
    remote.begin().unwrap();
    remote.reserve().unwrap();
    remote.end().unwrap();
    let is_free = AtomicBool::new(false);
    thread::scope(|scope| {
        let waits = scope.spawn(|| {
            local.begin().unwrap();
            assert!(is_free.load(Ordering::Acquire));
            local.end().unwrap();
        });
        thread::sleep(Duration::from_millis(50));
        write(&mut remote, 1, 7);
        is_free.store(true, Ordering::Release);
        // The reset of a system releases the disk without a channel program.
        remote.release().unwrap();
        waits.join().unwrap();
    });
    assert_eq!(read(&mut local, 1), 7);

    // A system that goes away loses its reservation.
    remote.begin().unwrap();
    remote.reserve().unwrap();
    drop(remote);
    assert_eq!(read(&mut local, 1), 7);
}

#[test]
fn a_client_connects_again() {
    let bench = Bench::new("again");
    let (mut local, mut remote) = (bench.local(Access::ReadWrite), bench.remote(None));
    assert_eq!(read(&mut remote, 1), 0);
    bench.server.close();
    write(&mut local, 1, 5);
    bench.server.open(&format!("127.0.0.1:{}", bench.port)).unwrap();
    assert_eq!(read(&mut remote, 1), 5);

    // Without the reservation, a different system could change the disk.
    remote.begin().unwrap();
    remote.reserve().unwrap();
    remote.end().unwrap();
    bench.server.close();
    bench.server.open(&format!("127.0.0.1:{}", bench.port)).unwrap();
    remote.begin().unwrap_err();
    assert_eq!(read(&mut remote, 1), 5);

    // The device gets a different medium.
    drop(local);
    let _other = bench.share(
        open(&bench.directory.0.join("disk.ckd"), None, Access::ReadOnly).unwrap(),
        Access::ReadOnly,
        None,
    );
    assert_eq!(read(&mut remote, 1), 5);
    remote.begin().unwrap();
    remote.select(0, 1).unwrap();
    remote.change(13..14).unwrap()[0] = 6;
    assert!(matches!(remote.flush(), Err(DiskError::Host(_))));
}

#[test]
fn a_client_can_wait_while_the_server_starts_again() {
    let bench = Bench::new("end");
    let (mut local, mut remote) = (bench.local(Access::ReadWrite), bench.remote(None));
    local.begin().unwrap();
    thread::scope(|scope| {
        scope.spawn(|| remote.begin().unwrap());
        thread::sleep(Duration::from_millis(50));
        bench.server.close();
        bench.server.open(&format!("127.0.0.1:{}", bench.port)).unwrap();
        thread::sleep(Duration::from_millis(50));
        local.end().unwrap();
    });
}

#[test]
fn a_disk_can_have_a_server_between() {
    let (first, second) = (Bench::new("hop-1"), Bench::new("hop-2"));
    let mut local = first.local(Access::ReadWrite);
    let near = RemoteStore::open(first.address(), false, None).unwrap();
    let mut near =
        Disk::new(second.share(Box::new(near), Access::ReadWrite, None), Access::ReadWrite);
    let mut far = second.remote(None);
    write(&mut local, 2, 1);
    assert_eq!((read(&mut far, 2), read(&mut near, 2)), (1, 1));
    write(&mut local, 2, 2);
    assert_eq!((read(&mut near, 2), read(&mut far, 2)), (2, 2));
    write(&mut far, 2, 3);
    assert_eq!((read(&mut near, 2), read(&mut local, 2)), (3, 3));
}

#[test]
fn a_disk_with_blocks_can_be_remote() {
    let bench = Bench::new("blocks");
    let path = bench.directory.0.join("disk.fba");
    let model = BlockModel::named("3370").unwrap();
    NewBlockDisk { blocks: BLOCKS, ..NewBlockDisk::new(model, "test01") }.create(&path).unwrap();
    let mut image =
        BlockImage::open(Path::new(&path), None, Access::ReadWrite, Part::default()).unwrap();
    image.store = bench.share(image.store, image.access, Some((image.blocks, image.group_blocks)));
    let mut local = BlockDisk::new(image);
    let store = RemoteStore::open(bench.address(), true, Some(2)).unwrap();
    assert_eq!(store.properties(), RemoteDisk::Blocks(BLOCKS));
    let mut remote = BlockDisk::new(BlockImage::remote(store, BLOCKS, Access::ReadWrite));

    for (block, value) in [(0, 1), (119, 2), (120, 3), (1000, 4)] {
        remote.disk().begin().unwrap();
        remote.change(block, 1).unwrap().fill(value);
        remote.disk().end().unwrap();
        local.disk().begin().unwrap();
        assert!(local.read(block, 1).unwrap().iter().all(|byte| *byte == value));
        local.change(block, 1).unwrap().fill(value + 10);
        local.disk().end().unwrap();
        assert_eq!(remote.disk().begin().unwrap(), Changes::Tracks(vec![block / 120]));
        assert!(remote.read(block, 1).unwrap().iter().all(|byte| *byte == value + 10));
        remote.disk().end().unwrap();
    }
    assert!(RemoteStore::open(bench.address(), false, None).is_err());
}

#[test]
fn the_server_refuses_some_clients() {
    let bench = Bench::new("refuse");
    let fail = || RemoteStore::open(bench.address(), false, None).err().unwrap().to_string();
    assert_eq!(fail(), "the server answered: device not found");
    let _local = bench.local(Access::ReadWrite);
    let mut others: Vec<_> = (0..MOST_CLIENTS).map(|_| bench.remote(None)).collect();
    assert_eq!(fail(), "the server answered: too many connections");
    others.truncate(1);
    // A different thread of the server removes the client.
    while RemoteStore::open(bench.address(), false, None).is_err() {
        thread::yield_now();
    }
    assert_eq!(read(&mut others[0], 3), 0);
}
