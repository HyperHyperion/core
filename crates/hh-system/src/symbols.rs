// SPDX-License-Identifier: QPL-1.0
//  HSCUTL.C    (C) Copyright Ivan Warren & Others, 2003-2012
//              (C) Copyright TurboHercules, SAS 2010-2011
//              (C) and others 2011-2024
// Translated to Rust from hscutl.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The symbols that the configuration, the commands and the logo of the terminals can contain.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use hh_text::symbols::resolve;
use jiff::ZonedDateTime;

/// The values of symbols, such as `$(VERSION)`.
///
/// The operator and the configuration can define symbols. If a symbol is not defined, its value
/// comes from the environment of the host program.
#[derive(Debug, Default)]
pub struct Symbols {
    values: Mutex<BTreeMap<String, String>>,
}

impl Symbols {
    /// Makes the symbols that describe the emulator and the host.
    pub fn new() -> Self {
        let symbols = Self::default();
        for (name, value) in [
            ("VERSION", env!("CARGO_PKG_VERSION")),
            ("HOSTOS", std::env::consts::OS),
            ("HOSTARCH", std::env::consts::ARCH),
            ("HOSTNAME", &hh_host::name()),
        ] {
            symbols.define(name, value);
        }
        symbols
    }

    /// Locks the values.
    fn values(&self) -> MutexGuard<'_, BTreeMap<String, String>> {
        self.values.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Defines a symbol, or changes its value.
    ///
    /// - `name`: the name. Uppercase and lowercase letters are different.
    /// - `value`: the value.
    pub fn define(&self, name: impl Into<String>, value: impl Into<String>) {
        self.values().insert(name.into(), value.into());
    }

    /// Removes a symbol. It returns false if the symbol did not exist.
    ///
    /// - `name`: the name.
    pub fn remove(&self, name: &str) -> bool {
        self.values().remove(name).is_some()
    }

    /// Returns the names and the values of all symbols, in alphabetical sequence.
    pub fn all(&self) -> Vec<(String, String)> {
        self.values().iter().map(|(name, value)| (name.clone(), value.clone())).collect()
    }

    /// Returns the value of a symbol. `DATE` and `TIME` are always the local time.
    ///
    /// - `name`: the name.
    pub fn get(&self, name: &str) -> Option<String> {
        match name.to_ascii_uppercase().as_str() {
            "DATE" => Some(ZonedDateTime::now().strftime("%Y%m%d").to_string()),
            "TIME" => Some(ZonedDateTime::now().strftime("%H%M%S").to_string()),
            _ => self.values().get(name).cloned().or_else(|| std::env::var(name).ok()),
        }
    }

    /// Replaces the symbols in a text. The symbols for one device stay in the text, because
    /// their values are not known until the system makes the device.
    ///
    /// - `text`: the text.
    pub fn resolve(&self, text: &str) -> String {
        resolve(text, |name| match name {
            "CUU" | "CCUU" | "DEVN" | "CSS" => Some(format!("$({name})")),
            _ => self.get(name),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::Symbols;

    #[test]
    fn a_symbol_has_a_value() {
        let symbols = Symbols::new();
        symbols.define("PORT", "3270");
        assert_eq!(symbols.resolve("$(PORT) ${CUU=1} ${none=x}"), "3270 $(CUU) x");
        assert_eq!(symbols.resolve("$(DATE)").len(), 8);
        assert!(symbols.remove("PORT") && !symbols.remove("PORT"));
        assert_eq!(symbols.resolve("<$(PORT)>"), "<>");
        assert!(symbols.all().iter().any(|(name, _)| name == "VERSION"));
    }
}
