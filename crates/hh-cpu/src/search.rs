// SPDX-License-Identifier: QPL-1.0

//! Searches in byte buffers, for which the compiler makes vector instructions.
//!
//! A loop that stops at the first match does not become vector instructions. Thus
//! these functions first examine groups of bytes, and do not stop in a group. Then
//! they look for the exact byte in the group that contains it.

/// The number of bytes in a group.
const GROUP: usize = 32;

/// Returns the index of the first byte that passes a test.
///
/// - `bytes`: the buffer.
/// - `test`: the test. It must not have a branch, or the search is slow.
#[inline]
pub fn find(bytes: &[u8], test: impl Fn(u8) -> bool + Copy) -> Option<usize> {
    find_pair(bytes, bytes, |byte, _| test(byte))
}

/// Returns the first index at which the bytes of two buffers pass a test.
///
/// - `a`, `b`: the buffers. They have the same length.
/// - `test`: the test. It must not have a branch, or the search is slow.
#[inline]
pub fn find_pair(a: &[u8], b: &[u8], test: impl Fn(u8, u8) -> bool + Copy) -> Option<usize> {
    let (a_groups, _) = a.as_chunks::<GROUP>();
    let (b_groups, _) = b.as_chunks::<GROUP>();
    let without_match = a_groups
        .iter()
        .zip(b_groups)
        .take_while(|(a, b)| !a.iter().zip(*b).fold(false, |found, (&a, &b)| found | test(a, b)))
        .count();
    // The next group contains the match, or is the part after the last full group.
    let start = without_match * GROUP;
    let offset = a[start..].iter().zip(&b[start..]).position(|(&a, &b)| test(a, b))?;
    Some(start + offset)
}

/// Returns the first index at which two buffers are different.
///
/// - `a`, `b`: the buffers. They have the same length.
#[inline]
pub fn first_difference(a: &[u8], b: &[u8]) -> Option<usize> {
    find_pair(a, b, |a, b| a != b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_search_agrees_with_a_simple_loop() {
        for length in [0, 1, 31, 32, 33, 64, 100, 256] {
            let mut bytes = vec![0; length];
            assert_eq!(find(&bytes, |byte| byte == 7), None);
            for index in (0..length).rev() {
                bytes[index] = 7;
                assert_eq!(find(&bytes, |byte| byte == 7), Some(index));
                assert_eq!(first_difference(&bytes, &vec![0; length]), Some(index));
            }
        }
    }
}
