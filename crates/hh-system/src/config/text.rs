// SPDX-License-Identifier: QPL-1.0

//! Values that are text in a configuration file, but have a different type in the program.

use std::fmt;
use std::marker::PhantomData;
use std::str::FromStr;

use serde::de::{Deserializer, Error, Unexpected, Visitor};

/// Reads a value from a text.
struct TextVisitor<T>(PhantomData<T>);

impl<T: FromStr<Err: fmt::Display>> Visitor<'_> for TextVisitor<T> {
    type Value = T;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("text in quotation marks")
    }

    fn visit_str<E: Error>(self, text: &str) -> Result<T, E> {
        text.parse().map_err(E::custom)
    }

    // Without quotation marks, 0200 is the number 200 or 128. Thus the value would be wrong.
    fn visit_f64<E: Error>(self, number: f64) -> Result<T, E> {
        Err(E::invalid_type(Unexpected::Float(number), &self))
    }
}

/// Reads a value from a text. A number is an error.
///
/// - `deserializer`: the source.
pub(super) fn read<'de, T, D>(deserializer: D) -> Result<T, D::Error>
where
    T: FromStr<Err: fmt::Display>,
    D: Deserializer<'de>,
{
    // `deserialize_any` shows the type in the file. Then YAML does not change a number to text.
    deserializer.deserialize_any(TextVisitor(PhantomData))
}

/// The functions for a value that is not always in the file.
pub(super) mod optional {
    use super::*;
    use serde::Serializer;

    /// Writes a value as text.
    ///
    /// - `value`: the value.
    /// - `serializer`: the destination.
    pub(in super::super) fn serialize<T, S>(
        value: &Option<T>,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        T: fmt::Display,
        S: Serializer,
    {
        match value {
            Some(value) => serializer.collect_str(value),
            None => serializer.serialize_none(),
        }
    }

    /// Reads a value from a text.
    ///
    /// - `deserializer`: the source.
    pub(in super::super) fn deserialize<'de, T, D>(deserializer: D) -> Result<Option<T>, D::Error>
    where
        T: FromStr<Err: fmt::Display>,
        D: Deserializer<'de>,
    {
        read(deserializer).map(Some)
    }
}
