// SPDX-License-Identifier: QPL-1.0

//! Programs in files of the host, which the service processor can load without a device.

use std::fs;
use std::path::{Path, PathBuf};

use hh_machine::Image;

/// The place of the name that each Linux kernel for this architecture contains.
const LINUX_NAME: usize = 0x1_0008;
/// The name.
const LINUX: &[u8] = b"S390EP\0\x01";
/// The place of the address and the size of the initial RAM disk in a Linux kernel.
const RAM_DISK: usize = 0x1_0408;
/// The place of the command line in a Linux kernel.
const COMMAND_LINE: usize = 0x1_0480;
/// The place of the largest size of the command line. Kernels before version 5.17 have zeros.
const COMMAND_LINE_LIMIT: usize = 0x1_0430;
/// The largest size of the command line in these kernels.
const USUAL_COMMAND_LINE_LIMIT: usize = 896;
/// The RAM disk starts on a multiple of this address.
const MEGABYTE: usize = 1 << 20;

/// The data for a program that the operator selects.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProgramFiles {
    /// A Linux kernel, a core image, or a list of files. A list has the extension `.ins`.
    pub program: PathBuf,
    /// The initial RAM disk of Linux.
    pub ram_disk: Option<PathBuf>,
    /// The command line of Linux.
    pub command_line: Option<String>,
}

impl ProgramFiles {
    /// Reads the files. The result contains all parts of the program.
    pub fn read(&self) -> Result<Vec<Image>, String> {
        let is_list =
            self.program.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("ins"));
        let bytes = read(&self.program)?;
        let is_linux = bytes.get(LINUX_NAME..).is_some_and(|name| name.starts_with(LINUX));
        if is_linux {
            self.prepare_linux(bytes)
        } else if self.ram_disk.is_some() || self.command_line.is_some() {
            Err(format!("{} is not a Linux kernel", self.program.display()))
        } else if is_list {
            read_list(&self.program, &String::from_utf8_lossy(&bytes))
        } else {
            Ok(vec![Image { address: 0, bytes }])
        }
    }

    /// Writes the command line and the place of the RAM disk into a Linux kernel.
    ///
    /// - `kernel`: the kernel.
    fn prepare_linux(&self, mut kernel: Vec<u8>) -> Result<Vec<Image>, String> {
        if let Some(line) = &self.command_line {
            let field = kernel.get(COMMAND_LINE_LIMIT..).and_then(|bytes| bytes.first_chunk());
            let limit = match field.map_or(0, |&field| u64::from_be_bytes(field)) {
                0 => USUAL_COMMAND_LINE_LIMIT,
                limit => limit as usize,
            };
            // A zero byte ends the line.
            if line.len() >= limit {
                return Err(format!("the command line has more than {} characters", limit - 1));
            }
            let end = COMMAND_LINE + line.len() + 1;
            kernel.resize(kernel.len().max(end), 0);
            kernel[COMMAND_LINE..end - 1].copy_from_slice(line.as_bytes());
            kernel[end - 1] = 0;
        }
        let Some(path) = &self.ram_disk else {
            return Ok(vec![Image { address: 0, bytes: kernel }]);
        };
        let bytes = read(path)?;
        let address = kernel.len().next_multiple_of(MEGABYTE) as u64;
        let end = RAM_DISK + 16;
        kernel.resize(kernel.len().max(end), 0);
        let place = [address, bytes.len() as u64].map(u64::to_be_bytes);
        kernel[RAM_DISK..end].copy_from_slice(place.as_flattened());
        Ok(vec![Image { address: 0, bytes: kernel }, Image { address, bytes }])
    }
}

/// Reads a file.
///
/// - `path`: the file.
fn read(path: &Path) -> Result<Vec<u8>, String> {
    fs::read(path).map_err(|error| format!("{}: {error}", path.display()))
}

/// Reads the files in a list. Each line has the name of a file and an address. The name is
/// relative to the directory of the list.
///
/// - `path`: the list.
/// - `text`: the contents of the list.
fn read_list(path: &Path, text: &str) -> Result<Vec<Image>, String> {
    let directory = path.parent().unwrap_or(Path::new(""));
    let mut images = Vec::new();
    for (number, line) in (1..).zip(text.lines()) {
        let mut words = line.split_whitespace();
        let Some(name) = words.next().filter(|name| !name.starts_with(['*', '#'])) else {
            continue;
        };
        let address = words.next().map_or(Some(0), address);
        let address = address.ok_or_else(|| {
            format!("{}, line {number}: the address is not correct", path.display())
        })?;
        images.push(Image { address, bytes: read(&directory.join(name))? });
    }
    Ok(images)
}

/// Reads an address: hexadecimal after `0x`, octal after `0`, and otherwise decimal.
///
/// - `text`: the address.
fn address(text: &str) -> Option<u64> {
    let (digits, radix) = match text.strip_prefix('0') {
        Some(rest) if rest.starts_with(['x', 'X']) => (&rest[1..], 16),
        Some(rest) if !rest.is_empty() => (rest, 8),
        _ => (text, 10),
    };
    u64::from_str_radix(digits, radix).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes files into a new directory.
    ///
    /// - `name`: the name of the directory.
    /// - `files`: the names and the contents of the files.
    fn directory(name: &str, files: &[(&str, &[u8])]) -> PathBuf {
        let directory = std::env::temp_dir().join(format!("hh-{name}-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        for (name, bytes) in files {
            fs::write(directory.join(name), bytes).unwrap();
        }
        directory
    }

    #[test]
    fn a_list_contains_the_places_of_the_files() {
        let list = b"* comment\none 0x10\n\n# comment\ntwo 010 more\ntwo\none 16";
        let files: [(&str, &[u8]); 4] =
            [("a.ins", list), ("one", &[1]), ("two", &[2]), ("bad.INS", b"\none 0xG")];
        let directory = directory("list", &files);
        let program = directory.join("a.ins");
        let images = ProgramFiles { program, ..ProgramFiles::default() }.read().unwrap();
        let places: Vec<_> = images.iter().map(|image| (image.address, image.bytes[0])).collect();
        assert_eq!(places, [(16, 1), (8, 2), (0, 2), (16, 1)]);
        let program = directory.join("bad.INS");
        let error = ProgramFiles { program, ..ProgramFiles::default() }.read().unwrap_err();
        assert!(error.ends_with("bad.INS, line 2: the address is not correct"), "{error}");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_linux_kernel_receives_its_command_line_and_ram_disk() {
        let mut kernel = vec![0xFF; 0x1_1000];
        kernel[LINUX_NAME..][..LINUX.len()].copy_from_slice(LINUX);
        kernel[COMMAND_LINE_LIMIT..][..8].copy_from_slice(&5_u64.to_be_bytes());
        let directory = directory("linux", &[("kernel", &kernel), ("disk", &[7; 3])]);
        let mut files = ProgramFiles {
            program: directory.join("kernel"),
            ram_disk: Some(directory.join("disk")),
            command_line: Some("a=Bc".to_owned()),
        };
        let images = files.read().unwrap();
        assert_eq!(&images[0].bytes[COMMAND_LINE..][..6], b"a=Bc\0\xFF");
        let place = [0, 0, 0, 0, 0, 0x10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3];
        assert_eq!(&images[0].bytes[RAM_DISK..][..16], &place);
        assert_eq!(images[1], Image { address: 0x10_0000, bytes: vec![7; 3] });

        files.command_line = Some("a=Bcd".to_owned());
        assert_eq!(files.read().unwrap_err(), "the command line has more than 4 characters");
        files.program = directory.join("disk");
        assert!(files.read().unwrap_err().ends_with("is not a Linux kernel"));
        fs::remove_dir_all(directory).unwrap();
    }
}
