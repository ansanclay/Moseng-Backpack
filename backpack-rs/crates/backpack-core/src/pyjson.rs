//! JSON text exactly as the Python app writes it, so sidecars and settings
//! stay byte-identical whichever app saved them last:
//! `Path.write_text(json.dumps(obj, indent=2, ensure_ascii=...))`.

use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::Path;

use serde::Serialize;

/// `json.dumps(obj, indent=2, ensure_ascii=ensure_ascii)`
pub fn dumps<T: Serialize + ?Sized>(value: &T, ensure_ascii: bool) -> String {
    let s = serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".to_string());
    if ensure_ascii { escape_non_ascii(&s) } else { s }
}

/// `Path.write_text(text, encoding="utf-8")` — text mode, so `\n` becomes the
/// platform line separator (CRLF on Windows), exactly like CPython.
pub fn write_text(path: &Path, text: &str) -> io::Result<()> {
    if cfg!(windows) { fs::write(path, text.replace('\n', "\r\n")) } else { fs::write(path, text) }
}

/// Python's `ensure_ascii=True`: every non-ASCII char as `\uXXXX` (UTF-16,
/// lowercase hex). Non-ASCII only ever occurs inside JSON strings, so a
/// char-level pass over the serialized text is exact.
fn escape_non_ascii(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut buf = [0u16; 2];
    for c in s.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            for unit in c.encode_utf16(&mut buf) {
                let _ = write!(out, "\\u{unit:04x}");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn matches_python_indent_layout() {
        let v = json!({"tags": ["a", "b"], "rating": 4, "e": [], "o": {}});
        assert_eq!(
            dumps(&v, false),
            "{\n  \"tags\": [\n    \"a\",\n    \"b\"\n  ],\n  \"rating\": 4,\n  \"e\": [],\n  \"o\": {}\n}"
        );
    }

    #[test]
    fn ensure_ascii_escapes_like_python() {
        // json.dumps("돌🙂", ensure_ascii=True) == '"\\ub3cc\\ud83d\\ude42"'
        assert_eq!(dumps("돌🙂", true), "\"\\ub3cc\\ud83d\\ude42\"");
        assert_eq!(dumps("돌", false), "\"돌\"");
    }
}
