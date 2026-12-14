//! Python-compatibility helpers for paths and `repr()` quoting.

use std::path::Path;

/// `str(Path(p))` on POSIX: collapse repeated separators and `.` segments,
/// keep `..`, preserve a leading `//`, and yield `.` for an empty result.
pub fn py_path_display(path: &Path) -> String {
    py_normalize_path(&path.to_string_lossy())
}

pub fn py_normalize_path(raw: &str) -> String {
    let leading = raw.chars().take_while(|c| *c == '/').count();
    let prefix = match leading {
        0 => "",
        1 => "/",
        2 => "//",
        _ => "/",
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in raw.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        parts.push(part);
    }
    if parts.is_empty() {
        if prefix.is_empty() {
            ".".to_string()
        } else {
            prefix.to_string()
        }
    } else {
        format!("{prefix}{}", parts.join("/"))
    }
}

/// `Path(p).name`: the last component of the normalized path, or empty.
pub fn py_path_name(raw: &str) -> String {
    let normalized = py_normalize_path(raw);
    if normalized == "." || normalized == "/" || normalized == "//" {
        return String::new();
    }
    normalized.rsplit('/').next().unwrap_or("").to_string()
}

/// Python `repr()` of a string, for the messages that embed `%r`.
pub fn python_repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(text.len() + 2);
    out.push(quote);
    for ch in text.chars() {
        if ch == quote || ch == '\\' {
            out.push('\\');
            out.push(ch);
        } else {
            match ch {
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                _ if is_py_printable(ch) => out.push(ch),
                _ if (ch as u32) < 0x100 => out.push_str(&format!("\\x{:02x}", ch as u32)),
                _ if (ch as u32) < 0x10000 => out.push_str(&format!("\\u{:04x}", ch as u32)),
                _ => out.push_str(&format!("\\U{:08x}", ch as u32)),
            }
        }
    }
    out.push(quote);
    out
}

fn is_py_printable(ch: char) -> bool {
    // Python `str.isprintable()`: everything except the Unicode "other" and
    // separator categories (space is the one printable separator). This
    // approximation covers the ASCII and common-unicode cases the staging
    // messages can carry.
    !ch.is_control() && ch != '\u{2028}' && ch != '\u{2029}' && ch != '\u{feff}'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_display_matches_pathlib() {
        let cases = [
            ("./x", "x"),
            ("a//b", "a/b"),
            ("x/", "x"),
            ("/a//b/", "/a/b"),
            (".", "."),
            ("./", "."),
            ("", "."),
            ("/", "/"),
            ("//a/b", "//a/b"),
            ("///a", "/a"),
            ("a/./b", "a/b"),
            ("a/../b", "a/../b"),
            ("../x", "../x"),
            ("x/.", "x"),
        ];
        for (raw, want) in cases {
            assert_eq!(py_normalize_path(raw), want, "{raw}");
        }
    }
    #[test]
    fn path_name_matches_pathlib() {
        assert_eq!(py_path_name("a/b.bin"), "b.bin");
        assert_eq!(py_path_name("./x"), "x");
        assert_eq!(py_path_name("."), "");
        assert_eq!(py_path_name("/"), "");
        assert_eq!(py_path_name("dir/"), "dir");
    }
    #[test]
    fn repr_matches_python() {
        assert_eq!(python_repr("nope"), "'nope'");
        assert_eq!(python_repr("a'b"), "\"a'b\"");
        assert_eq!(python_repr("a\"b"), "'a\"b'");
        assert_eq!(python_repr("a'b\"c"), "'a\\'b\"c'");
        assert_eq!(python_repr("a\\b"), "'a\\\\b'");
        assert_eq!(python_repr("a\nb"), "'a\\nb'");
        assert_eq!(python_repr(""), "''");
    }
}
