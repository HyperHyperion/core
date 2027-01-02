// SPDX-License-Identifier: QPL-1.0
// HTTPSERV.C   (C) Copyright Jan Jaeger, 2002-2012
//              (C) Copyright TurboHercules, SAS 2010-2011
// Translated to Rust from httpserv.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The files that the user puts into the directory of the server.

use std::fs;
use std::path::{Component, Path};

use super::request::{Request, Response};

/// The page that the server shows if the user has no own page.
const PAGE: &str = include_str!("page.html");
/// The names of the first page.
const FIRST_PAGES: [&str; 2] = ["index.html", "hercules.html"];

/// The formats of files, and the extensions of their names.
const TYPES: [(&str, &[&str]); 9] = [
    ("text/html; charset=utf-8", &["html", "htm"]),
    ("text/plain; charset=utf-8", &["txt", "jcl"]),
    ("text/css", &["css"]),
    ("text/javascript", &["js"]),
    ("application/json", &["json"]),
    ("image/svg+xml", &["svg"]),
    ("image/png", &["png"]),
    ("image/jpeg", &["jpg", "jpeg"]),
    ("image/gif", &["gif"]),
];

/// Reads the file of a request.
///
/// - `root`: the directory with the files. Its name is absolute.
/// - `request`: the request.
pub fn answer(root: Option<&Path>, request: &Request) -> Response {
    let missing = || Response::error(404, "The file does not exist");
    let read = |name: &str| root.and_then(|root| read(root, name));
    if request.path == "/" {
        return FIRST_PAGES.into_iter().find_map(read).unwrap_or_else(|| {
            Response::new("text/html; charset=utf-8", PAGE).with_header(
                "Content-Security-Policy: default-src 'none'; connect-src 'self'; \
                 script-src 'unsafe-inline'; style-src 'unsafe-inline'",
            )
        });
    }
    read(request.path.trim_start_matches('/')).unwrap_or_else(missing)
}

/// Reads a file. The result is `None` if it does not exist, or is not in the directory.
///
/// - `root`: the directory.
/// - `name`: the name of the file in the directory.
fn read(root: &Path, name: &str) -> Option<Response> {
    // On Windows, a name such as `\\host\file` would open a connection to a different computer.
    if !Path::new(name).components().all(|part| matches!(part, Component::Normal(_))) {
        return None;
    }
    // A link can have its target in a different directory. Only the full name shows this.
    let path = fs::canonicalize(root.join(name)).ok()?;
    if !path.starts_with(root) || !path.is_file() {
        return None;
    }
    let extension = path.extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
    let known = TYPES.iter().find(|(_, extensions)| extensions.contains(&extension.as_str()));
    let content_type = known.map_or("application/octet-stream", |known| known.0);
    fs::read(&path).ok().map(|data| Response::new(content_type, data))
}
