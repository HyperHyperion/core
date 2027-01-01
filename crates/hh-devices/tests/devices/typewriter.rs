// SPDX-License-Identifier: QPL-1.0

//! Tests of the console typewriter.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use hh_devices::typewriter::{Input, Station, Typewriter, WindowTypewriter};

use crate::guest;

/// A window that keeps the messages for the test.
#[derive(Clone, Default)]
struct Window(Arc<Mutex<Vec<String>>>);

impl Station for Window {
    fn show(&self, line: &str) {
        self.0.lock().unwrap().push(line.to_owned());
    }

    fn ask(&self) {
        self.show("?");
    }

    fn ring(&self) {
        self.show("!");
    }
}

#[test]
fn a_line_waits_until_the_program_reads_it() {
    let window = Window::default();
    let typewriter = WindowTypewriter::new(Box::new(window.clone()), true, Default::default());
    assert!(typewriter.enter("old"));
    assert!(typewriter.enter("new\t\u{20AC}"));
    let read = || typewriter.wait_for_input(Duration::ZERO).unwrap();
    assert_eq!(read(), Some(Input::Data(guest("new  "))));
    typewriter.ask().unwrap();
    assert_eq!(*window.0.lock().unwrap(), ["?"]);
    assert_eq!(read(), None);
    assert!(!typewriter.enter("text"), "the program waits for the line");
    assert_eq!(read(), Some(Input::Data(guest("text"))));
    typewriter.ask().unwrap();
    typewriter.end_use();
    assert!(typewriter.enter("next"), "the channel program ended");
}

#[test]
fn the_text_can_have_more_lines() {
    let window = Window::default();
    let typewriter = WindowTypewriter::new(Box::new(window.clone()), false, Default::default());
    typewriter.print(&mut guest("one\r\ntwo\n\nlast\u{7}"), true).unwrap();
    typewriter.ring().unwrap();
    typewriter.ask().unwrap();
    assert_eq!(*window.0.lock().unwrap(), ["one", "two", "", "last ", "!"]);
}
