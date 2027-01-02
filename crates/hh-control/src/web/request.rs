// SPDX-License-Identifier: QPL-1.0
// HTTPSERV.C   (C) Copyright Jan Jaeger, 2002-2012
//              (C) Copyright TurboHercules, SAS 2010-2011
// Translated to Rust from httpserv.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The requests and the responses of HTTP. Each connection has one request.

use std::io;
use std::time::{Duration, Instant};

use hh_host::acceptor::{Stream, is_temporary};

/// The largest number of bytes before the contents of a request.
const LONGEST_HEAD: usize = 16 << 10;
/// The largest number of bytes in the contents.
const LONGEST_BODY: usize = 64 << 10;
/// The longest time for a request.
const LIMIT: Duration = Duration::from_secs(10);

/// A request of a client.
#[derive(Debug, Default)]
pub struct Request {
    /// The client sent data, and does not only ask for them.
    is_post: bool,
    /// The path, without the part after the question mark.
    pub path: String,
    /// The names of the headers in lowercase letters, and their values.
    headers: Vec<(String, String)>,
    /// The names and the values in the address and in the contents.
    variables: Vec<(String, String)>,
}

impl Request {
    /// Reads a request. The result is `None` if the client closed the connection, and a response
    /// if the request is not correct.
    ///
    /// - `stream`: the connection.
    pub fn read(stream: &dyn Stream) -> Option<Result<Self, Response>> {
        let begin = Instant::now();
        let (mut data, mut part) = (Vec::new(), vec![0; 4 << 10]);
        // The position after the headers.
        let mut body = None;
        loop {
            if let Some((start, length)) = body {
                if data.len() >= start + length {
                    let (head, contents) = data.split_at(start);
                    return Some(Self::parse(head, &contents[..length]));
                }
            } else if let Some(start) = find_body(&data) {
                let length = Self::parse(&data[..start], &[]).ok().and_then(|request| {
                    request.header("content-length").map_or(Some(0), |text| text.parse().ok())
                });
                let Some(length) = length else {
                    return Some(Err(Response::error(400, "The request is not correct")));
                };
                if length > LONGEST_BODY {
                    return Some(Err(Response::error(413, "The request is too long")));
                }
                body = Some((start, length));
                continue;
            } else if data.len() > LONGEST_HEAD {
                return Some(Err(Response::error(431, "The request is too long")));
            }
            if begin.elapsed() > LIMIT {
                return None;
            }
            match stream.read(&mut part) {
                Ok(0) => return None,
                Ok(length) => data.extend_from_slice(&part[..length]),
                Err(error) if is_temporary(&error) => {}
                Err(_) => return None,
            }
        }
    }

    /// Reads the parts of a request.
    ///
    /// - `head`: the first line and the headers.
    /// - `body`: the contents.
    fn parse(head: &[u8], body: &[u8]) -> Result<Self, Response> {
        let incorrect = || Response::error(400, "The request is not correct");
        let head = std::str::from_utf8(head).map_err(|_| incorrect())?;
        let mut lines = head.lines();
        let mut words = lines.next().unwrap_or_default().split_whitespace();
        let (Some(method), Some(address)) = (words.next(), words.next()) else {
            return Err(incorrect());
        };
        let is_post = match method {
            "GET" => false,
            "POST" => true,
            _ => return Err(Response::error(405, "This server permits only GET and POST")),
        };
        let headers = lines
            .filter_map(|line| line.split_once(':'))
            .map(|(name, value)| (name.to_ascii_lowercase(), value.trim().to_owned()))
            .collect();
        let (path, query) = address.split_once('?').unwrap_or((address, ""));
        let mut variables = read_variables(query);
        variables.extend(read_variables(&String::from_utf8_lossy(body)));
        let path = format!("/{}", unescape(path).trim_start_matches('/'));
        Ok(Self { is_post, path, headers, variables })
    }

    /// Returns the value of a header.
    ///
    /// - `name`: the name in lowercase letters.
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|header| header.0 == name).map(|header| header.1.as_str())
    }

    /// Returns a value that the user or the program gave.
    ///
    /// - `name`: the name of the value.
    pub fn variable(&self, name: &str) -> Option<&str> {
        // The contents come after the address.
        self.variables.iter().rfind(|known| known.0 == name).map(|known| known.1.as_str())
    }

    /// Returns the user and the password, in the form of [`base64`].
    pub fn password(&self) -> Option<&str> {
        let (method, value) = self.header("authorization")?.split_once(' ')?;
        method.eq_ignore_ascii_case("basic").then(|| value.trim())
    }

    /// Returns true if the client used a name of this computer. A program that is not a browser
    /// can send no name.
    pub fn is_for_this_computer(&self) -> bool {
        self.header("host").is_none_or(|host| {
            let has_port = |port: &str| port.bytes().all(|byte| byte.is_ascii_digit());
            let name = match host.rsplit_once(':') {
                Some((name, port)) if has_port(port) => name,
                _ => host,
            };
            ["localhost", "127.0.0.1", "[::1]"].iter().any(|own| name.eq_ignore_ascii_case(own))
        })
    }

    /// Returns true if a page of a different site caused the request. Browsers tell this.
    pub fn is_from_other_site(&self) -> bool {
        let is_other_origin = self.header("origin").is_some_and(|origin| {
            origin.split_once("://").map(|(_, host)| host) != self.header("host")
        });
        let is_other_site = self
            .header("sec-fetch-site")
            .is_some_and(|site| !["same-origin", "none"].contains(&site));
        is_other_origin || is_other_site
    }

    /// Returns true if the client can change the machine. A browser does not always tell that a
    /// page of a different site caused a request without contents.
    pub fn can_change(&self) -> bool {
        let is_browser = self.header("user-agent").is_some_and(|name| name.starts_with("Mozilla"));
        self.is_post || !is_browser || self.header("sec-fetch-site").is_some()
    }
}

/// Finds the contents of a request. They come after an empty line.
///
/// - `data`: the data of the client.
fn find_body(data: &[u8]) -> Option<usize> {
    let find = |end: &[u8]| {
        data.windows(end.len()).position(|part| part == end).map(|start| start + end.len())
    };
    [find(b"\r\n\r\n"), find(b"\n\n")].into_iter().flatten().min()
}

/// Reads names and values, such as `a=1&b=2`.
///
/// - `text`: the text.
fn read_variables(text: &str) -> Vec<(String, String)> {
    text.trim()
        .split(['&', ';'])
        .filter_map(|part| part.split_once('='))
        .map(|(name, value)| {
            let read = |text: &str| unescape(&text.replace('+', " "));
            (read(name), read(value))
        })
        .collect()
}

/// Replaces each `%` and its two hexadecimal digits by the character.
///
/// - `text`: the text.
fn unescape(text: &str) -> String {
    let (mut bytes, mut rest) = (Vec::new(), text.as_bytes());
    while let Some((&first, after)) = rest.split_first() {
        let digit = |index: usize| char::from(*after.get(index)?).to_digit(16);
        (rest, _) = match (first, digit(0), digit(1)) {
            (b'%', Some(high), Some(low)) => (&after[2..], bytes.push((high * 16 + low) as u8)),
            _ => (after, bytes.push(first)),
        };
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Changes data to the text form of an authorization.
///
/// - `data`: the data.
pub fn base64(data: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let encode = |part: &[u8]| {
        let value = (0..3).fold(0, |value, index| {
            value << 8 | usize::from(part.get(index).copied().unwrap_or(0))
        });
        let length = part.len();
        // Three bytes become four characters. `=` is for each byte that does not exist.
        [18, 12, 6, 0].into_iter().enumerate().map(move |(index, shift)| {
            if index > length { '=' } else { char::from(DIGITS[value >> shift & 0x3F]) }
        })
    };
    data.chunks(3).map(|part| encode(part).collect::<String>()).collect()
}

/// A response of the server.
#[derive(Debug)]
pub struct Response {
    status: u16,
    content_type: &'static str,
    headers: Vec<&'static str>,
    body: Vec<u8>,
}

impl Response {
    /// Makes a response.
    ///
    /// - `content_type`: the format of the contents.
    /// - `body`: the contents.
    pub fn new(content_type: &'static str, body: impl Into<Vec<u8>>) -> Self {
        Self { status: 200, content_type, headers: Vec::new(), body: body.into() }
    }

    /// Makes a response that shows a problem.
    ///
    /// - `status`: the number of the problem.
    /// - `reason`: a sentence for the user.
    pub fn error(status: u16, reason: &str) -> Self {
        Self { status, ..Self::new("text/plain; charset=utf-8", format!("{reason}.\n")) }
    }

    /// Adds a header.
    ///
    /// - `header`: the full line.
    pub fn with_header(mut self, header: &'static str) -> Self {
        self.headers.push(header);
        self
    }

    /// Returns the number that shows if the request was successful.
    #[cfg(test)]
    pub fn status(&self) -> u16 {
        self.status
    }

    /// Sends the response.
    ///
    /// - `stream`: the connection.
    pub fn send(&self, stream: &dyn Stream) -> io::Result<()> {
        let reason = match self.status {
            200 => "OK",
            400 => "Bad Request",
            401 => "Unauthorized",
            403 => "Forbidden",
            404 => "Not Found",
            405 => "Method Not Allowed",
            413 => "Content Too Large",
            431 => "Request Header Fields Too Large",
            _ => "Internal Server Error",
        };
        let mut head = format!(
            "HTTP/1.1 {} {reason}\r\nContent-Type: {}\r\nContent-Length: {}\r\n\
             Connection: close\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n\
             X-Frame-Options: SAMEORIGIN\r\n",
            self.status,
            self.content_type,
            self.body.len()
        );
        for header in &self.headers {
            head += header;
            head += "\r\n";
        }
        stream.write_all(&[head.as_bytes(), b"\r\n", &self.body].concat())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads a request.
    ///
    /// - `head`: the lines before the contents.
    /// - `body`: the contents.
    fn parse(head: &str, body: &str) -> Request {
        Request::parse(head.as_bytes(), body.as_bytes()).unwrap()
    }

    #[test]
    fn a_request_has_variables() {
        let request = parse("POST //a%20b/c?x=1&y=a%2Bb+c%zz HTTP/1.0", "x=%C3%A9&z=");
        assert_eq!(request.path, "/a b/c");
        let values = ["x", "y", "z", "w"].map(|name| request.variable(name));
        assert_eq!(values, [Some("\u{e9}"), Some("a+b c%zz"), Some(""), None]);
        let status = |head: &str| Request::parse(head.as_bytes(), &[]).unwrap_err().status();
        assert_eq!([status(""), status("GET"), status("PUT / HTTP/1.0")], [400, 400, 405]);
    }

    #[test]
    fn a_page_of_a_different_site_is_known() {
        let check = |headers: &str| {
            let request = parse(&format!("GET / HTTP/1.1\r\nHost: localhost:80\r\n{headers}"), "");
            (request.is_from_other_site(), request.can_change())
        };
        assert_eq!(check("User-Agent: curl"), (false, true));
        assert_eq!(check("User-Agent: Mozilla/5.0"), (false, false));
        assert_eq!(check("User-Agent: Mozilla/5.0\r\nSec-Fetch-Site: none"), (false, true));
        assert_eq!(check("Origin: http://localhost:80"), (false, true));
        for other in ["Origin: http://a.example", "Origin: null", "Sec-Fetch-Site: cross-site"] {
            assert!(check(other).0, "{other}");
        }
        let is_own = |host: &str| {
            parse(&format!("GET / HTTP/1.1\r\nHost: {host}"), "").is_for_this_computer()
        };
        assert!(["localhost", "127.0.0.1:8081", "[::1]:80", "[::1]"].into_iter().all(is_own));
        assert!(!is_own("a.example:8081") && !is_own("localhost.a.example"));
    }

    #[test]
    fn a_password_has_a_text_form() {
        assert_eq!(
            ["", "a", "ab", "abc"].map(|text| base64(text.as_bytes())),
            ["", "YQ==", "YWI=", "YWJj"]
        );
        let request = parse("GET / HTTP/1.1\nAuthorization: basic  YWI6Yw==", "");
        assert_eq!(request.password(), Some("YWI6Yw=="));
    }
}
