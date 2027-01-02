// SPDX-License-Identifier: QPL-1.0

//! The JSON Schema of the formats that have a structure.
//!
//! An editor uses the schema to show the properties and to find errors. The definitions of the
//! properties make the schema. Thus the schema always agrees with the program.

use std::borrow::Cow;
use std::fmt::Write;
use std::marker::PhantomData;

use hh_machine::Architecture;
use schemars::generate::SchemaSettings;
use schemars::transform::{RecursiveTransform, Transform};
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde_json::Value;

use super::{DeviceNumbers, Hexadecimal, Name, PartitionNumber, StorageSize, TimeZone};

/// A value that is text in the file.
pub(super) trait TextForm {
    /// Examples of the text, if the description is not sufficient.
    const EXAMPLES: &[&str] = &[];

    /// Returns the regular expression for the full text. It must have the same meaning in
    /// JavaScript, which does not have all functions of the other languages.
    fn pattern() -> String;
}

impl TextForm for Architecture {
    const EXAMPLES: &[&str] = &["S/370", "ESA/390", "z/Arch"];

    fn pattern() -> String {
        Self::names().map(any_case).collect::<Vec<_>>().join("|")
    }
}

impl TextForm for StorageSize {
    const EXAMPLES: &[&str] = &["16M"];

    fn pattern() -> String {
        "[0-9]+[BKMGTPEbkmgtpe]?".to_owned()
    }
}

impl<const DIGITS: usize> TextForm for Hexadecimal<DIGITS> {
    fn pattern() -> String {
        format!("[0-9A-Fa-f]{{1,{DIGITS}}}")
    }
}

impl<const LENGTH: usize> TextForm for Name<LENGTH> {
    fn pattern() -> String {
        format!("[0-9A-Z]{{1,{LENGTH}}}")
    }
}

impl TextForm for PartitionNumber {
    const EXAMPLES: &[&str] = &["BASIC"];

    fn pattern() -> String {
        format!("{}|[0-9A-Fa-f]{{1,2}}", any_case("BASIC"))
    }
}

impl TextForm for TimeZone {
    const EXAMPLES: &[&str] = &["+0200"];

    fn pattern() -> String {
        "[+-]([01][0-9]|2[0-3])[0-5][0-9]".to_owned()
    }
}

impl TextForm for DeviceNumbers {
    const EXAMPLES: &[&str] = &["0200"];

    fn pattern() -> String {
        // One number, a range, or a number with a decimal count.
        const PART: &str = r"0*[0-9A-Fa-f]{1,4}(-0*[0-9A-Fa-f]{1,4}|\.[0-9]+)?";
        format!("(0*[0-3]:)?{PART}(,{PART})*")
    }
}

/// Makes a regular expression that accepts a text in uppercase and lowercase.
///
/// - `text`: the text. It contains only letters, digits and slashes.
fn any_case(text: &str) -> String {
    text.chars().fold(String::new(), |mut pattern, letter| {
        let (upper, lower) = (letter.to_ascii_uppercase(), letter.to_ascii_lowercase());
        let _ = if upper == lower {
            write!(pattern, "{letter}")
        } else {
            write!(pattern, "[{upper}{lower}]")
        };
        pattern
    })
}

/// The schema of a value that is text in the file.
pub(super) struct Text<T>(PhantomData<T>);

impl<T: TextForm> JsonSchema for Text<T> {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "Text".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        let mut schema = json_schema!({
            "type": "string",
            "pattern": format!("^({})$", T::pattern()),
        });
        if !T::EXAMPLES.is_empty() {
            schema.insert("examples".to_owned(), T::EXAMPLES.into());
        }
        schema
    }
}

/// Changes the parts of a schema that do not agree with the files.
///
/// - `schema`: one part of the schema.
fn adapt(schema: &mut Schema) {
    // A property without a value is absent. It is not `null`.
    if let Some(Value::Array(types)) = schema.get_mut("type") {
        types.retain(|name| name != "null");
        if let [name] = types.as_slice() {
            let name = name.clone();
            schema.insert("type".to_owned(), name);
        }
    }
    // These have a meaning only for Rust.
    for key in ["title", "format", "writeOnly"] {
        schema.remove(key);
    }
    // The lines of a comment become one line.
    if let Some(Value::String(description)) = schema.get_mut("description") {
        *description = description.replace('\n', " ");
    }
}

/// Returns the schema for the contents of a file, as the text of a JSON file.
pub(super) fn text<T: JsonSchema>() -> String {
    // Most editors know draft 7, but not all of them know the later versions.
    let settings = SchemaSettings::draft07().with(|settings| {
        settings.inline_subschemas = true;
    });
    let mut schema = settings.into_generator().into_root_schema_for::<T>();
    RecursiveTransform(adapt).transform(&mut schema);
    schema.insert("title".to_owned(), "HyperHyperion configuration".into());
    serde_json::to_string_pretty(&schema).expect("a schema is always correct JSON") + "\n"
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use regex::Regex;

    use super::*;

    /// Makes sure that a pattern accepts the same texts as the program.
    ///
    /// - `texts`: the texts.
    fn agrees<T: TextForm + FromStr>(texts: &[&str]) {
        let pattern = Regex::new(&format!("^({})$", T::pattern())).unwrap();
        for text in texts.iter().chain(T::EXAMPLES).chain(&["", " ", "x y"]) {
            assert_eq!(pattern.is_match(text), text.parse::<T>().is_ok(), "{text}: {pattern}");
        }
        assert!(T::EXAMPLES.iter().all(|text| pattern.is_match(text)));
    }

    #[test]
    fn the_patterns_agree_with_the_program() {
        agrees::<Architecture>(&["S/370", "esa/390", "ZARCH", "900", "s/360", "z/arch2"]);
        agrees::<StorageSize>(&["16", "4g", "2048K", "M", "1X", "-1", "1.5G"]);
        agrees::<Hexadecimal<4>>(&["3090", "a", "12345", "30G", "+123"]);
        agrees::<Name<4>>(&["ZZ01", "zz", "ABCDE"]);
        agrees::<PartitionNumber>(&["basic", "Basic", "A", "0a", "10", "100", "G"]);
        agrees::<TimeZone>(&["-0530", "+2359", "0200", "+2400", "+0060", "+200"]);
        agrees::<DeviceNumbers>(&[
            "200",
            "00000200",
            "1:200-20f",
            "0200.16,0280",
            "4:200",
            "12345",
            "200-",
            "200.",
            "200,",
            ",200",
            "200.A",
        ]);
    }
}
