// SPDX-License-Identifier: QPL-1.0

//! The tracks that the program used last.

/// The number of tracks that one disk keeps.
const SIZE: usize = 32;

/// A track in the cache.
struct Entry {
    /// The number of the track from the start of the disk. It is `None` if the entry is empty.
    number: Option<u32>,
    /// The time of the last use, as a number of uses.
    last_use: u64,
    image: Vec<u8>,
}

/// The tracks that the program used last. If the cache is full, a new track replaces the track
/// that the program did not use for the longest time.
#[derive(Default)]
pub(super) struct TrackCache {
    entries: Vec<Entry>,
    uses: u64,
}

impl TrackCache {
    /// Finds a track, and returns its position in the cache.
    ///
    /// - `number`: the number of the track.
    pub(super) fn find(&mut self, number: u32) -> Option<usize> {
        let place = self.entries.iter().position(|entry| entry.number == Some(number))?;
        self.use_entry(place);
        Some(place)
    }

    /// Prepares the buffer for a track that is not in the cache. It returns the position and the
    /// buffer.
    ///
    /// - `number`: the number of the track.
    /// - `size`: the number of bytes in the image of a track.
    pub(super) fn replace(&mut self, number: u32, size: usize) -> (usize, &mut [u8]) {
        let empty = self.entries.iter().position(|entry| entry.number.is_none());
        let place = empty.unwrap_or_else(|| {
            if self.entries.len() < SIZE {
                self.entries.push(Entry { number: None, last_use: 0, image: vec![0; size] });
                return self.entries.len() - 1;
            }
            let uses = self.entries.iter().map(|entry| entry.last_use).enumerate();
            uses.min_by_key(|(_, last_use)| *last_use).map_or(0, |(place, _)| place)
        });
        self.entries[place].number = Some(number);
        self.use_entry(place);
        (place, &mut self.entries[place].image)
    }

    /// Removes a track.
    ///
    /// - `place`: the position in the cache.
    pub(super) fn remove(&mut self, place: usize) {
        self.entries[place].number = None;
    }

    /// Removes tracks.
    ///
    /// - `must_go`: returns true for the number of a track to remove.
    pub(super) fn forget(&mut self, must_go: impl Fn(u32) -> bool) {
        for entry in &mut self.entries {
            entry.number = entry.number.filter(|number| !must_go(*number));
        }
    }

    /// Returns true if an entry contains a track.
    ///
    /// - `place`: the position in the cache.
    pub(super) fn has_track(&self, place: usize) -> bool {
        self.entries[place].number.is_some()
    }

    /// Returns the number of a track.
    ///
    /// - `place`: the position in the cache.
    pub(super) fn number(&self, place: usize) -> u32 {
        self.entries[place].number.expect("the entry contains a track")
    }

    /// Returns the image of a track.
    ///
    /// - `place`: the position in the cache.
    pub(super) fn image(&self, place: usize) -> &[u8] {
        &self.entries[place].image
    }

    /// Returns the image of a track, to change it.
    ///
    /// - `place`: the position in the cache.
    pub(super) fn image_mut(&mut self, place: usize) -> &mut [u8] {
        &mut self.entries[place].image
    }

    /// Records that the program uses a track.
    ///
    /// - `place`: the position in the cache.
    fn use_entry(&mut self, place: usize) {
        self.uses += 1;
        self.entries[place].last_use = self.uses;
    }
}
