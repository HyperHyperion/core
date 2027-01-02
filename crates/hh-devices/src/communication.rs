// SPDX-License-Identifier: QPL-1.0

//! Communications controllers, which connect the program to terminals at a distance.
//!
//! [`mod@line`] contains the lines of an adapter 2703, where the program itself does the protocol.
//!
//! A [`FrontEnd`] is a controller 3705 with its control program. The program of the machine
//! speaks with it in the format of Systems Network Architecture. The controller has one
//! terminal, which a person connects through a port of the host:
//!
//! - [`mod@unit`] contains the format of the messages.
//! - [`network`] contains the state of the network, without a connection to the host.

mod front_end;
pub mod line;
pub mod network;
pub mod unit;

pub use front_end::{Counts, FrontEnd, Trace};
