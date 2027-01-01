// SPDX-License-Identifier: QPL-1.0

//! Tests of the devices. Each test uses files in its own folder.

mod cards;
mod paper;
mod typewriter;

use std::fs;
use std::path::PathBuf;

use hh_text::CodePage;

/// A folder of the host for one test. The value removes the folder when the test ends.
struct Folder(PathBuf);

impl Folder {
    /// Makes an empty folder.
    ///
    /// - `name`: a name that no other test uses.
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("hh-devices-{name}-{}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    /// Returns the path of a file.
    ///
    /// - `name`: the name of the file.
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    /// Makes a file, and returns its path.
    ///
    /// - `name`: the name of the file.
    /// - `data`: the data.
    fn file(&self, name: &str, data: &[u8]) -> PathBuf {
        fs::write(self.path(name), data).unwrap();
        self.path(name)
    }

    /// Returns the text of a file.
    ///
    /// - `name`: the name of the file.
    fn text(&self, name: &str) -> String {
        String::from_utf8(fs::read(self.path(name)).unwrap()).unwrap()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Converts text to the character set of the guest.
///
/// - `text`: the text.
fn guest(text: &str) -> Vec<u8> {
    let mut text = text.as_bytes().to_vec();
    <&CodePage>::default().encode(&mut text);
    text
}
