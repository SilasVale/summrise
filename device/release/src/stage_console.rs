//! Byte-exact port of `scripts/stage-console-linux.py`: the two steps of the
//! Linux console staging that bash is the wrong tool for.
//!
//! `lockstep` is the G1 half of the Linux staging: it proves that the page
//! files a console will serve are the very bytes embedded in the binary being
//! staged, and writes the manifest that names both plus a deterministic
//! gzipped-tar bundle of the page files. `render` fills a template and
//! refuses to publish one with a token left in it.
//!
//! Compatibility contract with the Python original:
//! - designed refusals reproduce the Python `fail()` messages verbatim and
//!   exit 2 in the bin (`stage-console-linux: <msg>` on stderr);
//! - the manifest JSON is byte-identical (`json.dumps(..., indent=2,
//!   sort_keys=True)` with `ensure_ascii` escaping, plus a trailing `\n`);
//! - the bundle's tar payload is byte-identical to Python `tarfile` output
//!   (ustar headers, mtime/uid/gid 0, mode 0644, 10240-byte record padding)
//!   and the gzip framing matches (`mtime=0`, `XFL=2`, `OS=255`, CRC32/ISIZE
//!   trailer). One pinned deviation: the *deflate stream* is produced by the
//!   pure-Rust `zlib-rs` backend instead of the host C zlib Python used, so
//!   for larger inputs the `.tar.gz` bytes (and therefore its sha256) may
//!   differ from a Python run while the decompressed tar is identical and
//!   the stream stays deterministic on every host. The corpus pins only the
//!   gzip header/trailer and the decompressed tar; that small inputs happen to
//!   agree byte-for-byte is an observation, not a golden.
//! - Python paths that crash with a traceback (unreadable inputs, unwritable
//!   outputs, non-UTF-8 template) exit 1 here as well, with the exception's
//!   last line (`[Errno N] ...`) instead of the full traceback; that text is
//!   inherently implementation-shaped and is not byte-compared.
//! - `Path.read_text()` newline translation (`\r\n`/`\r` -> `\n`) is
//!   reproduced for `render` templates, as are `pathlib` string
//!   normalization and `repr()` quoting in messages.

mod bundle;
mod lockstep;
mod py_helpers;
mod types;

pub use bundle::{gzip_bytes, manifest_json, tar_bytes};
pub use lockstep::{lockstep, version_is_digits_and_dots};
pub use py_helpers::{py_normalize_path, py_path_display, py_path_name, python_repr};
use types::{read_file, refusal, write_file};
pub use types::{LockstepRequest, RenderRequest, StageConsoleError, PAGE_FILES, PLATFORM, SCHEMA};

/// Python `Path.read_text()` universal-newline translation.
pub fn normalize_newlines(text: &str) -> String {
    if !text.contains('\r') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(ch);
        }
    }
    out
}

/// `re.findall(r'__[A-Z0-9_]+__', text)` with the regex engine's greedy
/// match-and-backtrack semantics, deduplicated by the caller's set.
pub fn leftover_tokens(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let is_token_char = |b: u8| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_';
    let mut found = Vec::new();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] != b'_' || bytes[i + 1] != b'_' {
            i += 1;
            continue;
        }
        // Maximal run of token chars after the opening '__'...
        let run_start = i + 2;
        let mut run_end = run_start;
        while run_end < bytes.len() && is_token_char(bytes[run_end]) {
            run_end += 1;
        }
        // ...then backtrack until the closing '__' fits.
        let mut matched: Option<usize> = None;
        let mut end = run_end;
        while end > run_start {
            if end + 1 < bytes.len() && bytes[end] == b'_' && bytes[end + 1] == b'_' {
                matched = Some(end + 2);
                break;
            }
            end -= 1;
        }
        match matched {
            Some(token_end) => {
                found.push(text[i..token_end].to_string());
                i = token_end;
            }
            None => i += 1,
        }
    }
    found
}

/// Fill `__TOKEN__` placeholders and refuse a leftover, in assignment order.
pub fn render(request: &RenderRequest) -> Result<(), StageConsoleError> {
    let raw = read_file(&request.template)?;
    let text = match std::str::from_utf8(&raw) {
        Ok(text) => text.to_string(),
        Err(err) => {
            return Err(StageConsoleError::DecodeFailed {
                path: request.template.clone(),
                valid_up_to: err.valid_up_to(),
            })
        }
    };
    let mut text = normalize_newlines(&text);
    for assignment in &request.set {
        let Some(eq) = assignment.find('=') else {
            return Err(refusal(format!(
                "--set wants KEY=VALUE, got {}",
                python_repr(assignment)
            )));
        };
        let (key, value) = (&assignment[..eq], &assignment[eq + 1..]);
        if key.is_empty() {
            return Err(refusal(format!(
                "--set wants KEY=VALUE, got {}",
                python_repr(assignment)
            )));
        }
        let token = format!("__{key}__");
        text = text.replace(&token, value);
    }
    let leftover: std::collections::BTreeSet<String> = leftover_tokens(&text).into_iter().collect();
    if !leftover.is_empty() {
        let list: Vec<String> = leftover.into_iter().collect();
        return Err(refusal(format!(
            "the rendered {} still has placeholder(s): {}",
            request.out_display,
            list.join(", ")
        )));
    }
    write_file(&request.out, text.as_bytes())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leftover_scanner_matches_regex() {
        let tokens = |s: &str| leftover_tokens(s);
        assert_eq!(tokens("__K__"), ["__K__"]);
        assert_eq!(tokens("x__ABC_123__y"), ["__ABC_123__"]);
        assert_eq!(tokens("__A__B__"), ["__A__B__"]);
        assert_eq!(tokens("___A__"), ["___A__"]);
        assert!(tokens("__abc__").is_empty());
        assert!(tokens("____").is_empty());
        assert!(tokens("__A_B").is_empty());
        assert_eq!(tokens("__A__ __A__"), ["__A__", "__A__"]);
        assert_eq!(tokens("__A___"), ["__A___"]);
    }

    #[test]
    fn newline_translation_matches_read_text() {
        assert_eq!(normalize_newlines("a\r\nb\rc\n"), "a\nb\nc\n");
        assert_eq!(normalize_newlines("plain"), "plain");
        assert_eq!(normalize_newlines("\r\r\n"), "\n\n");
    }
}
