// SPDX-License-Identifier: QPL-1.0

//! The interface for other programs that control the emulator, such as a program with windows.
//!
//! A client sends one JSON-RPC 2.0 request in each line, and gets one response in each line.
//! `docs/CONTROL.md` describes the protocol. A browser can use the web server, which
//! `docs/WEB.md` describes.
//!
//! - [`EventLog`] keeps the events of the machine, so that a client can read earlier ones.
//! - [`Control`] accepts the clients.
//! - `client` does the work for one client.
//! - `methods` contains the functions that a client can call.
//! - `protocol` contains the types of the messages.
//! - [`WebServer`] is the web server.

mod client;
mod control;
mod log;
mod methods;
mod protocol;
mod web;

pub use control::{Control, OpenError};
pub use log::EventLog;
pub use web::WebServer;
