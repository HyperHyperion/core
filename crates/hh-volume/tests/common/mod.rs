// SPDX-License-Identifier: QPL-1.0

//! The parts that more than one group of tests uses.

use std::fs;
use std::path::PathBuf;

/// A directory for the files of a test. The test removes it at its end.
pub struct Directory(pub PathBuf);

impl Directory {
    /// Makes the directory.
    ///
    /// - `name`: the name of the test, which no other test has.
    pub fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("hh-volume-{}-{name}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    /// Writes a file, and returns its name.
    ///
    /// - `name`: the name in the directory.
    /// - `contents`: the contents.
    pub fn file(&self, name: &str, contents: &[u8]) -> String {
        let path = self.0.join(name);
        fs::write(&path, contents).unwrap();
        path.to_str().unwrap().to_owned()
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
