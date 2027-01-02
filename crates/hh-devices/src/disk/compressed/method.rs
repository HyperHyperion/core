// SPDX-License-Identifier: QPL-1.0
// CCKDDASD.C   (C) Copyright Roger Bowler, 1999-2012
//              (C) Copyright Greg Smith, 2002-2012
//              (C) and others 2013-2022
// Translated to Rust from cckddasd.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The image of a track, and the smaller image in the file.

use std::io;

use super::super::invalid;
use super::super::track::HOME_LENGTH;
use crate::compression::Compression;

/// Compression does not make a shorter track sufficiently small.
const SHORTEST: usize = 512;
/// The bits of the first byte of a track that contain the code of the method.
const CODE_MASK: u8 = 0x03;

/// Makes a track smaller. The home address stays as it is, but its first byte contains the code of
/// the method. If the method does not make the track smaller, the result is the track.
///
/// - `method`: the method.
/// - `track`: the image of the track, to its end.
/// - `level`: the level of the compression. If it is not from 1 to 9, the method uses its usual
///   level.
pub(super) fn compress(method: Compression, track: &[u8], level: i16) -> Vec<u8> {
    let level = u32::try_from(level).ok().filter(|level| (1..=9).contains(level));
    let (home, records) = track.split_at(HOME_LENGTH);
    // The result must be smaller than the track.
    let mut small = vec![0; track.len().saturating_sub(1)];
    let length = if track.len() < SHORTEST {
        None
    } else {
        method.compress(records, &mut small[HOME_LENGTH..], level)
    };
    let Some(length) = length else { return track.to_vec() };
    small[..HOME_LENGTH].copy_from_slice(home);
    small[0] = method.code();
    small.truncate(HOME_LENGTH + length);
    small
}

/// Makes the image of a track from the bytes in the file.
///
/// - `small`: the bytes in the file.
/// - `image`: the buffer for the image. The bytes after the track become zeros.
pub(super) fn expand(small: &[u8], image: &mut [u8]) -> io::Result<()> {
    /// Makes the error for data that are not correct.
    fn damaged() -> io::Error {
        invalid("the data of a compressed track are not correct")
    }
    let (home, records) = small.split_at_checked(HOME_LENGTH).ok_or_else(damaged)?;
    let method = Compression::from_code(home[0] & CODE_MASK).ok_or_else(damaged)?;
    let (image_home, image_records) = image.split_at_mut(HOME_LENGTH);
    image_home.copy_from_slice(home);
    image_home[0] = 0;
    let length = method.expand(records, image_records).ok_or_else(damaged)?;
    image_records[length..].fill(0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::super::track::{TrackBuilder, used_length};
    use super::*;

    #[test]
    fn a_track_becomes_smaller_and_returns() {
        let mut track = TrackBuilder::new(1, 2);
        for number in 0..40_u8 {
            track.record(b"key", &[number; 800]);
        }
        let image = track.finish(40_960);
        let used = &image[..used_length(&image)];
        for method in [Compression::None, Compression::Zlib, Compression::Bzip2] {
            let small = compress(method, used, -1);
            assert_eq!(small[..HOME_LENGTH], [method.code(), 0, 1, 0, 2]);
            assert_eq!(small.len() < 2000, method != Compression::None);
            let mut result = vec![0xFF; image.len()];
            expand(&small, &mut result).unwrap();
            assert_eq!(result, image);
            assert!(expand(&small[..small.len() - 1], &mut vec![0; 20_000]).is_err());
        }
    }

    #[test]
    fn data_that_do_not_become_smaller_stay() {
        // These numbers have no pattern.
        let next = |state: &mut u32| {
            *state = state.wrapping_mul(0x41C6_4E6D).wrapping_add(12345);
            Some((*state >> 16) as u8)
        };
        let track: Vec<u8> = [0; 5].into_iter().chain((0..5000).scan(1, |s, _| next(s))).collect();
        for method in [Compression::Zlib, Compression::Bzip2] {
            assert_eq!(compress(method, &track, 9), track);
            assert_eq!(compress(method, &track[..500], 9), track[..500]);
        }
    }
}
