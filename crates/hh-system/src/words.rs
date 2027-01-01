// SPDX-License-Identifier: QPL-1.0
//  HSCUTL.C    (C) Copyright Ivan Warren & Others, 2003-2012
//              (C) Copyright TurboHercules, SAS 2010-2011
//              (C) and others 2011-2024
// Translated to Rust from hscutl.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! The words of a line that the operator or a configuration file contains.

/// Divides a line into words.
///
/// Spaces are between the words. A part of a word in quotation marks or apostrophes can contain
/// spaces, and it ends the word. A word that starts with `#` starts a comment, unless it is the
/// first word.
///
/// - `line`: the line.
pub fn words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut rest = line.trim_start();
    while !rest.is_empty() && (words.is_empty() || !rest.starts_with('#')) {
        let end = rest.find(|c: char| c.is_whitespace() || c == '"' || c == '\'');
        let (start, after) = rest.split_at(end.unwrap_or(rest.len()));
        let mut word = start.to_owned();
        rest = after;
        if let Some(mark @ ('"' | '\'')) = after.chars().next() {
            let quoted = &after[1..];
            let (text, after) = quoted.split_once(mark).unwrap_or((quoted, ""));
            word.push_str(text);
            rest = after;
        }
        words.push(word);
        rest = rest.trim_start();
    }
    words
}

#[cfg(test)]
mod tests {
    use super::words;

    #[test]
    fn a_line_has_words() {
        for (line, expected) in [
            ("", &[][..]),
            ("  mainsize\t16 # megabytes", &["mainsize", "16"]),
            ("# mainsize 16", &["#", "mainsize", "16"]),
            (
                "000C 3505 \"my cards.txt\" 'a\"b' x#y",
                &["000C", "3505", "my cards.txt", "a\"b", "x#y"],
            ),
            ("sf=\"a b\"c \"\"", &["sf=a b", "c", ""]),
            ("\"no end", &["no end"]),
        ] {
            assert_eq!(words(line), expected, "{line}");
        }
    }
}
