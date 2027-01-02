// SPDX-License-Identifier: QPL-1.0
// CCKDDASD.C   (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright Greg Smith, 2002-2012
//              (C) and others 2013-2022
// HETLIB.C    (C) Copyright Leland Lucius, 2000-2012
//             (C) and others 2013-2023
// HETLIB.C     (C) Copyright Leland Lucius, 2000-2009
// Translated to Rust from cckddasd.c and hetlib.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The methods that make the data of disks and tapes smaller.

/// A method to make data smaller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compression {
    /// The data stay as they are.
    None,
    /// The zlib format, which is fast.
    Zlib,
    /// The bzip2 format, which makes smaller files, but is much slower.
    Bzip2,
}

impl Compression {
    /// Returns the code of the method. The files of disks and of tapes use the same codes.
    pub(crate) fn code(self) -> u8 {
        self as u8
    }

    /// Returns the method for a code.
    ///
    /// - `code`: the code in the file.
    pub(crate) fn from_code(code: u8) -> Option<Self> {
        [Self::None, Self::Zlib, Self::Bzip2].into_iter().find(|method| method.code() == code)
    }

    /// Makes data smaller, and returns the length of the result. It is `None` if the result does
    /// not fit, or if the method does not change the data.
    ///
    /// - `data`: the data.
    /// - `small`: the buffer for the result.
    /// - `level`: the level of the compression, from 1 to 9. If it is `None`, the method uses its
    ///   usual level.
    pub(crate) fn compress(
        self,
        data: &[u8],
        small: &mut [u8],
        level: Option<u32>,
    ) -> Option<usize> {
        match self {
            Self::None => None,
            Self::Zlib => {
                let level = level.map_or_else(Default::default, flate2::Compression::new);
                let mut stream = flate2::Compress::new(level, true);
                let status = stream.compress(data, small, flate2::FlushCompress::Finish);
                let is_complete = matches!(status, Ok(flate2::Status::StreamEnd));
                is_complete.then(|| stream.total_out() as usize)
            }
            Self::Bzip2 => {
                /// The usual level of Hyperion.
                const USUAL: u32 = 5;
                let level = bzip2::Compression::new(level.unwrap_or(USUAL));
                let mut stream = bzip2::Compress::new(level, 0);
                let status = stream.compress(data, small, bzip2::Action::Finish);
                let is_complete = matches!(status, Ok(bzip2::Status::StreamEnd));
                is_complete.then(|| stream.total_out() as usize)
            }
        }
    }

    /// Makes the initial data again, and returns their length. It is `None` if the data are not
    /// correct or do not fit.
    ///
    /// - `small`: the result of [`Compression::compress`].
    /// - `data`: the buffer for the initial data.
    pub(crate) fn expand(self, small: &[u8], data: &mut [u8]) -> Option<usize> {
        match self {
            Self::None => {
                data.get_mut(..small.len())?.copy_from_slice(small);
                Some(small.len())
            }
            Self::Zlib => {
                let mut stream = flate2::Decompress::new(true);
                let status = stream.decompress(small, data, flate2::FlushDecompress::Finish);
                let is_complete = matches!(status, Ok(flate2::Status::StreamEnd));
                is_complete.then(|| stream.total_out() as usize)
            }
            Self::Bzip2 => {
                let mut stream = bzip2::Decompress::new(false);
                let status = stream.decompress(small, data);
                let is_complete = matches!(status, Ok(bzip2::Status::StreamEnd));
                is_complete.then(|| stream.total_out() as usize)
            }
        }
    }
}
