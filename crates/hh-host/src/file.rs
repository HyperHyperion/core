// SPDX-License-Identifier: QPL-1.0

//! Access to any position of a file, with one call to the host.

use std::fs::File;
use std::io;
#[cfg(windows)]
use std::io::ErrorKind;

#[cfg(unix)]
use std::os::unix::fs::FileExt;
#[cfg(windows)]
use std::os::windows::fs::FileExt;

/// Reads bytes from a file. A file that ends too soon is an error.
///
/// - `file`: the file.
/// - `data`: the buffer to fill.
/// - `offset`: the position in the file.
pub fn read_at(file: &File, data: &mut [u8], offset: u64) -> io::Result<()> {
    #[cfg(unix)]
    return file.read_exact_at(data, offset);
    #[cfg(windows)]
    {
        let mut done = 0;
        while done < data.len() {
            match file.seek_read(&mut data[done..], offset + done as u64) {
                Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
                Ok(count) => done += count,
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

/// Writes bytes to a file.
///
/// - `file`: the file.
/// - `data`: the bytes.
/// - `offset`: the position in the file.
pub fn write_at(file: &File, data: &[u8], offset: u64) -> io::Result<()> {
    #[cfg(unix)]
    return file.write_all_at(data, offset);
    #[cfg(windows)]
    {
        let mut done = 0;
        while done < data.len() {
            match file.seek_write(&data[done..], offset + done as u64) {
                Ok(0) => return Err(ErrorKind::WriteZero.into()),
                Ok(count) => done += count,
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}
