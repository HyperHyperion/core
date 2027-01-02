// SPDX-License-Identifier: QPL-1.0

//! Tests of the tape files.

use std::fs;
use std::path::PathBuf;

use super::*;

/// A folder for one test. The value removes the folder when the test ends.
struct Folder(PathBuf);

impl Folder {
    /// Makes a folder.
    ///
    /// - `name`: a name that no other test uses.
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("hh-tape-{name}-{}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    /// Returns the path of a file in the folder.
    ///
    /// - `name`: the name of the file.
    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    /// Writes a file, and returns its path.
    ///
    /// - `name`: the name of the file.
    /// - `data`: its contents.
    fn write(&self, name: &str, data: &[u8]) -> PathBuf {
        fs::write(self.file(name), data).unwrap();
        self.file(name)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Opens a tape that has no end.
///
/// - `path`: the name of the file.
/// - `options`: the properties of the file.
fn tape(path: &Path, options: &ImageOptions) -> Tape {
    Tape::new(open(path, options).unwrap(), TapeLength::default())
}

/// Returns data that a compression method makes smaller.
///
/// - `seed`: a number that selects the data.
/// - `length`: the number of bytes.
fn data(seed: usize, length: usize) -> Vec<u8> {
    (0..length).map(|index| ((index / 50) * (seed + 3)) as u8).collect()
}

/// Returns the next block of a tape, or `None` for a tape mark.
///
/// - `tape`: the tape.
fn next(tape: &mut Tape) -> Option<Vec<u8>> {
    let mut block = vec![1, 2, 3];
    (tape.read(&mut block).unwrap() == Item::Block).then_some(block)
}

/// The names of the files, each with the name of its format.
const FILES: [(&str, &str); 4] =
    [("a.aws", "AWS"), ("a.het", "HET"), ("a.fkt", "FakeTape"), ("other", "AWS")];

#[test]
fn blocks_return_in_the_two_directions() {
    let folder = Folder::new("blocks");
    for (name, format) in FILES {
        let path = folder.file(name);
        let blocks = [data(1, 80), data(2, 32_760), data(3, 1), data(4, 65_535)];
        let mut reel = tape(&path, &ImageOptions::default());
        assert_eq!((reel.image().format(), reel.image().is_read_only()), (format, false));
        for block in &blocks {
            reel.write(Item::Block, block).unwrap();
        }
        reel.write(Item::Mark, &[]).unwrap();
        reel.write(Item::Block, &blocks[0]).unwrap();
        reel.write(Item::Mark, &[]).unwrap();
        reel.synchronize().unwrap();
        assert_eq!((reel.block(), reel.file()), (7, 3));
        drop(reel);

        let mut reel = tape(&path, &ImageOptions { is_read_only: true, ..Default::default() });
        assert!(reel.is_at_start());
        for block in &blocks {
            assert_eq!(next(&mut reel).as_ref(), Some(block));
        }
        assert_eq!(next(&mut reel), None);
        assert_eq!(reel.file(), 2);
        assert!(matches!(reel.write(Item::Mark, &[]), Err(TapeError::ReadOnly)));
        reel.forward_file().unwrap();
        assert!(matches!(reel.forward(), Err(TapeError::Empty)));
        assert_eq!(reel.block(), 7);
        reel.backward_file().unwrap();
        let mut block = Vec::new();
        assert_eq!(reel.read_backward(&mut block).unwrap(), Item::Block);
        assert_eq!(block, blocks[0]);
        assert_eq!(reel.read_backward(&mut block).unwrap(), Item::Mark);
        for expected in blocks.iter().rev() {
            assert_eq!(reel.read_backward(&mut block).unwrap(), Item::Block);
            assert_eq!(&block, expected);
        }
        assert!(matches!(reel.backward(), Err(TapeError::AtStart)));
        assert!(reel.is_at_start());
        for number in [3, 1, 5, 0] {
            reel.locate(number).unwrap();
            assert_eq!(reel.block(), number);
        }
        reel.locate(5).unwrap();
        assert_eq!(next(&mut reel).as_ref(), Some(&blocks[0]));
    }
}

#[test]
fn a_new_tape_has_two_tape_marks() {
    let folder = Folder::new("new");
    for (name, _) in FILES {
        let path = folder.file(name);
        let mut reel = tape(&path, &ImageOptions::default());
        assert_eq!([next(&mut reel), next(&mut reel)], [None, None]);
        assert!(matches!(reel.forward(), Err(TapeError::Empty)));
    }
    assert_eq!(fs::read(folder.file("a.aws")).unwrap(), [0, 0, 0, 0, 0x40, 0, 0, 0, 0, 0, 0x40, 0]);
    assert_eq!(fs::read(folder.file("a.fkt")).unwrap(), b"000000000000000000000000");
    let read_only = ImageOptions { is_read_only: true, ..Default::default() };
    assert!(open(&folder.file("absent.aws"), &read_only).is_err());
    assert!(open(&folder.file("absent.tdf"), &ImageOptions::default()).is_err());
    assert!(!folder.file("absent.tdf").exists());
}

#[test]
fn a_write_removes_the_data_after_it() {
    let folder = Folder::new("truncate");
    for (name, _) in FILES {
        let mut reel = tape(&folder.file(name), &ImageOptions::default());
        for seed in 0..5 {
            reel.write(Item::Block, &data(seed, 500)).unwrap();
        }
        reel.locate(2).unwrap();
        reel.write(Item::Block, &data(9, 400)).unwrap();
        assert!(matches!(reel.forward(), Err(TapeError::Empty)));
        // The header of the new block has the length of the block before it.
        reel.backward().unwrap();
        let mut block = Vec::new();
        reel.read_backward(&mut block).unwrap();
        assert_eq!(block, data(1, 500));
        reel.erase().unwrap();
        assert!(matches!(reel.forward(), Err(TapeError::Empty)));
        reel.rewind();
        assert_eq!(next(&mut reel), Some(data(0, 500)));
    }
}

#[test]
fn a_long_block_has_more_than_one_part() {
    let folder = Folder::new("parts");
    for compression in [Compression::None, Compression::Zlib, Compression::Bzip2] {
        let path = folder.file(&format!("{compression:?}.het"));
        let options = ImageOptions {
            compression: Some(compression),
            chunk_size: 4096,
            ..ImageOptions::default()
        };
        let noise = |index: usize| (index.wrapping_mul(0x9E37_79B1) >> 13) as u8;
        let blocks = [data(1, 300_000), (0..100_000).map(noise).collect(), data(2, 4096)];
        let mut reel = tape(&path, &options);
        for block in &blocks {
            reel.write(Item::Block, block).unwrap();
        }
        for block in blocks.iter().rev() {
            let mut read = Vec::new();
            reel.read_backward(&mut read).unwrap();
            assert_eq!(&read, block);
        }
        let is_small = fs::metadata(&path).unwrap().len() < 150_000;
        assert_eq!(is_small, compression != Compression::None);
        let too_long = vec![0; LONGEST_BLOCK + 1];
        assert!(matches!(reel.write(Item::Block, &too_long), Err(TapeError::TooLong)));
    }
    let mut reel = tape(&folder.file("long.fkt"), &ImageOptions::default());
    assert!(matches!(reel.write(Item::Block, &[0; 65_536]), Err(TapeError::TooLong)));
}

#[test]
fn the_contents_select_the_format() {
    let folder = Folder::new("contents");
    let options = ImageOptions { is_read_only: true, ..Default::default() };
    for (name, contents, format) in [
        ("one.tape", &b"000000050005abcde"[..], "FakeTape"),
        ("two.fkt", &[1, 0, 0, 0, 0xA0, 0, 7], "AWS"),
        ("three.het", &[1, 0, 0, 0, 0xA0, 0, 7], "HET"),
        ("four.aws", &[1, 0, 0, 0, 0xA1, 0, 7], "HET"),
        ("five.aws", &[1, 0, 0, 0, 0xA0, 0x80, 7], "HET"),
        ("six.het", &[0, 0, 0, 0, 0x40, 0], "HET"),
    ] {
        let image = open(&folder.write(name, contents), &options).unwrap();
        assert_eq!(image.format(), format, "{name}");
    }
}

#[test]
fn a_damaged_tape_gives_an_error() {
    let folder = Folder::new("damage");
    for (contents, is_expected) in [
        (&[5, 0, 0, 0, 0xA0, 0, 1, 2][..], (|e| matches!(e, TapeError::Incomplete)) as fn(_) -> _),
        (&[5, 0, 0], |e| matches!(e, TapeError::Incomplete)),
        (&[1, 0, 0, 0, 0x80, 0, 1, 0, 0, 1, 0, 0x40, 0], |e| matches!(e, TapeError::Damaged)),
        (&[1, 0, 0, 0, 0xA3, 0, 1], |e| matches!(e, TapeError::UnknownMethod)),
        (&[2, 0, 0, 0, 0xA1, 0, 1, 2], |e| matches!(e, TapeError::Damaged)),
        (b"000000050004abcde", |e| matches!(e, TapeError::Damaged)),
    ] {
        let mut reel = tape(&folder.write("bad", contents), &ImageOptions::default());
        let error = reel.read(&mut Vec::new()).unwrap_err();
        assert!(is_expected(error), "{contents:?}");
        assert!(reel.is_at_start());
    }
}

#[test]
fn a_tape_knows_its_end() {
    let folder = Folder::new("end");
    let length = TapeLength { longest: 10_000, margin: 4000, is_strict: true };
    let image = open(&folder.file("a.aws"), &ImageOptions::default()).unwrap();
    let mut reel = Tape::new(image, length);
    assert!(!reel.is_near_end());
    reel.write(Item::Block, &[0; 5000]).unwrap();
    assert!(!reel.is_near_end());
    reel.write(Item::Block, &[0; 2000]).unwrap();
    assert!(reel.is_near_end());
    assert!(matches!(reel.write(Item::Block, &[0; 5000]), Err(TapeError::Full)));
    reel.rewind();
    assert!(!reel.is_near_end());
}

#[test]
fn an_optical_disc_contains_a_tape() {
    let folder = Folder::new("optical");
    folder.write("text.txt", b"first\r\nsecond\n\x1Aignored");
    folder.write("fixed", &data(1, 250));
    let mut headers = Vec::new();
    for length in [20_u32, 3] {
        headers.extend([length.to_le_bytes(), [0; 4], *b"@HDF", [0; 4]].concat());
        headers.extend(data(5, length as usize));
        headers.resize(headers.len().next_multiple_of(16), 0);
    }
    headers.extend([[0xFF; 4], [0; 4], *b"@HDF", [0; 4]].concat());
    folder.write("with headers", &headers);
    let description = b"@TDF\r\ntext.txt TEXT\r\nfixed FIXED RECSIZE 100\r\nTM\r\n\
                        \"with headers\" headers\r\nEOT\r\nabsent TEXT\r\n";
    let mut reel = tape(&folder.write("a.tdf", description), &ImageOptions::default());
    let text = |text: &str| {
        let mut text = text.as_bytes().to_vec();
        <&CodePage>::default().encode(&mut text);
        Some(text)
    };
    let fixed = data(1, 250);
    let expected = [
        text("first"),
        text("second"),
        None,
        Some(fixed[..100].to_vec()),
        Some(fixed[100..200].to_vec()),
        Some(fixed[200..].to_vec()),
        None,
        None,
        Some(data(5, 20)),
        Some(data(5, 3)),
        None,
    ];
    for item in &expected {
        assert_eq!(&next(&mut reel), item);
    }
    // The end of the tape has only tape marks.
    assert_eq!([next(&mut reel), next(&mut reel)], [None, None]);
    reel.locate(0).unwrap();
    reel.locate(expected.len() as u32).unwrap();
    for item in expected.iter().rev() {
        let mut block = Vec::new();
        let found = reel.read_backward(&mut block).unwrap();
        assert_eq!((found == Item::Block).then_some(block).as_ref(), item.as_ref());
    }
    assert!(matches!(reel.backward(), Err(TapeError::AtStart)));
    for bad in ["@TDF\n", "TDF\nx TEXT", "@TDF\nfixed FIXED", "@TDF\nfixed", "@TDF\nx OTHER"] {
        let path = folder.write("bad.tdf", bad.as_bytes());
        assert!(open(&path, &ImageOptions::default()).is_err(), "{bad:?}");
    }
}
