//! Loading and saving JSON in apiproof's canonical form (docs/SPEC.md §11).
//!
//! Collections are stored as the loaded [`Value`] tree. With serde_json's
//! `preserve_order` feature every object keeps its key order, and with
//! `arbitrary_precision` every number keeps its original text, so loading and
//! saving a canonical file changes nothing.

use std::path::Path;

use serde_json::Value;

/// A JSON syntax error with a 1-based position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonError {
    pub line: usize,
    pub column: usize,
    pub message: String,
}

/// Parses JSON text. A leading UTF-8 byte order mark is ignored.
pub fn parse(text: &str) -> Result<Value, JsonError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    serde_json::from_str(text).map_err(|e| {
        let full = e.to_string();
        // serde_json appends " at line N column M"; the position has its own fields.
        let message = match full.rfind(" at line ") {
            Some(i) => full[..i].to_string(),
            None => full,
        };
        JsonError {
            line: e.line(),
            column: e.column().max(1),
            message,
        }
    })
}

/// Serializes a value in canonical form: 2-space indent, `\n` line endings,
/// non-ASCII written as-is, and a single trailing newline.
pub fn to_canonical_string(value: &Value) -> String {
    let mut out = serde_json::to_string_pretty(value).expect("JSON values always serialize");
    out.push('\n');
    out
}

/// Writes a value to `path` in canonical form.
pub fn write_canonical(path: &Path, value: &Value) -> std::io::Result<()> {
    std::fs::write(path, to_canonical_string(value))
}

/// Compact JSON text of a value, cut to `max` characters for use in messages.
pub(crate) fn compact(value: &Value, max: usize) -> String {
    let text = value.to_string();
    if text.chars().count() <= max {
        text
    } else {
        let cut: String = text.chars().take(max).collect();
        format!("{cut}…")
    }
}

/// The JSON type name of a value, as used in diagnostics.
pub(crate) fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syntax_errors_have_positions() {
        let err = parse("{\n  \"a\": 1,\n}").unwrap_err();
        assert_eq!(err.line, 3);
        assert!(!err.message.contains(" at line "), "{}", err.message);
    }

    #[test]
    fn numbers_keep_their_text() {
        let text = "{\n  \"a\": 1.10,\n  \"b\": 10000000000000000000001,\n  \"c\": -0.0\n}\n";
        assert_eq!(to_canonical_string(&parse(text).unwrap()), text);
        // The one normalization: exponents get a lower-case `e` and a sign.
        assert_eq!(
            to_canonical_string(&parse("[1E3]").unwrap()),
            "[\n  1e+3\n]\n"
        );
    }

    #[test]
    fn non_ascii_and_slashes_are_not_escaped() {
        let text = "{\n  \"url\": \"http://x/é\"\n}\n";
        assert_eq!(to_canonical_string(&parse(text).unwrap()), text);
    }
}
