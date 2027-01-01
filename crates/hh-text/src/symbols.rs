// SPDX-License-Identifier: QPL-1.0
//  HSCUTL.C    (C) Copyright Ivan Warren & Others, 2003-2012
//              (C) Copyright TurboHercules, SAS 2010-2011
//              (C) and others 2011-2024
// Translated to Rust from hscutl.c, Hyperion commit
// e4b3c8b8a65cbbcaa81f41601ddfae5f99903c27.

//! Symbols in a text, such as `$(VERSION)` or `${PORT=3270}`.

/// Replaces the symbols in a text with their values.
///
/// A symbol has the form `$(NAME)` or `${NAME}`. The name can have a default value after `=` or
/// `:=`, which is for a symbol without a value. A symbol that has no value and no default goes
/// away. The function does not examine the values for other symbols.
///
/// - `text`: the text.
/// - `value`: returns the value of a symbol.
pub fn resolve(text: &str, value: impl Fn(&str) -> Option<String>) -> String {
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('$') {
        let (before, symbol) = rest.split_at(start);
        result.push_str(before);
        let end = match symbol.as_bytes().get(1) {
            Some(b'(') => symbol.find(')'),
            Some(b'{') => symbol.find('}'),
            _ => None,
        };
        let Some(end) = end else {
            result.push('$');
            rest = &symbol[1..];
            continue;
        };
        let specification = &symbol[2..end];
        let (name, default) = specification.split_once('=').unwrap_or((specification, ""));
        let name = name.split(':').next().unwrap_or_default();
        match value(name).filter(|value| !value.is_empty()) {
            Some(value) => result.push_str(&value),
            None => result.push_str(default),
        }
        rest = &symbol[end + 1..];
    }
    result + rest
}

#[cfg(test)]
mod tests {
    use super::resolve;

    /// Returns the value of the only symbol, `A`.
    ///
    /// - `name`: the name.
    fn value(name: &str) -> Option<String> {
        (name == "A").then(|| "$(A)".to_owned())
    }

    #[test]
    fn symbols_have_values_and_defaults() {
        for (text, result) in [
            ("none", "none"),
            ("<$(A)${A}>", "<$(A)$(A)>"),
            ("$(B)|${B=b}|${B:=c=d}|${A=b}", "|b|c=d|$(A)"),
            ("$5 $(A $", "$5 $(A $"),
            ("$$(A)", "$$(A)"),
        ] {
            assert_eq!(resolve(text, value), result, "{text}");
        }
    }
}
