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

use std::fmt;
use std::path::{Path, PathBuf};

mod bundle;

use bundle::page_bytes;
pub use bundle::{gzip_bytes, manifest_json, tar_bytes};

pub const PLATFORM: &str = "linux";
pub const SCHEMA: u32 = 1;
/// The page files the console serves, in the order `sorted()` checks them.
pub const PAGE_FILES: [&str; 2] = ["icon.png", "index.html"];

/// Everything `lockstep` needs, mirroring the Python subcommand's options.
#[derive(Debug, Clone)]
pub struct LockstepRequest {
    pub exe: PathBuf,
    pub page_dir: PathBuf,
    pub icon: Option<PathBuf>,
    pub version: String,
    pub manifest: PathBuf,
    pub bundle: PathBuf,
}

/// Everything `render` needs.
#[derive(Debug, Clone)]
pub struct RenderRequest {
    pub template: PathBuf,
    pub out: PathBuf,
    /// Raw `KEY=VALUE` assignments, in argv order.
    pub set: Vec<String>,
    /// The `--out` argument as given (the Python leftover message prints the
    /// raw argument, not the normalized `Path`).
    pub out_display: String,
}

/// Failure modes, split by the Python original's exit codes: a designed
/// refusal is exit 2, an unhandled I/O or decode failure is exit 1.
#[derive(Debug)]
pub enum StageConsoleError {
    /// `fail(message)` in Python: printed as `stage-console-linux: <msg>`.
    Refusal(String),
    /// An OS error reading `path` (Python: unhandled `OSError`, exit 1).
    ReadFailed {
        path: PathBuf,
        source: std::io::Error,
    },
    /// An OS error writing `path` (Python: unhandled `OSError`, exit 1).
    WriteFailed {
        path: PathBuf,
        source: std::io::Error,
    },
    /// The template is not UTF-8 (Python: unhandled `UnicodeDecodeError`).
    DecodeFailed { path: PathBuf, valid_up_to: usize },
}

impl fmt::Display for StageConsoleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StageConsoleError::Refusal(message) => write!(f, "{message}"),
            StageConsoleError::ReadFailed { path, source } => {
                write!(f, "{}", os_error_line(source, path))
            }
            StageConsoleError::WriteFailed { path, source } => {
                write!(f, "{}", os_error_line(source, path))
            }
            StageConsoleError::DecodeFailed { path, valid_up_to } => write!(
                f,
                "UnicodeDecodeError: 'utf-8' codec can't decode bytes in position \
                 {valid_up_to} in template {}: invalid start byte",
                py_path_display(path)
            ),
        }
    }
}

impl std::error::Error for StageConsoleError {}

fn os_error_line(source: &std::io::Error, path: &Path) -> String {
    // The last line of the Python traceback, e.g.
    // `FileNotFoundError: [Errno 2] No such file or directory: 'x'`.
    let (class, errno, text) = match source.kind() {
        std::io::ErrorKind::NotFound => ("FileNotFoundError", 2, "No such file or directory"),
        std::io::ErrorKind::PermissionDenied => ("PermissionError", 13, "Permission denied"),
        std::io::ErrorKind::IsADirectory => ("IsADirectoryError", 21, "Is a directory"),
        std::io::ErrorKind::AlreadyExists => ("FileExistsError", 17, "File exists"),
        std::io::ErrorKind::NotADirectory => ("NotADirectoryError", 20, "Not a directory"),
        std::io::ErrorKind::InvalidInput => ("ValueError", 22, "Invalid argument"),
        _ => ("OSError", source.raw_os_error().unwrap_or(0), "I/O error"),
    };
    format!(
        "{class}: [Errno {errno}] {text}: {}",
        python_repr(&py_path_display(path))
    )
}

fn refusal(message: String) -> StageConsoleError {
    StageConsoleError::Refusal(message)
}

fn read_file(path: &Path) -> Result<Vec<u8>, StageConsoleError> {
    std::fs::read(path).map_err(|source| StageConsoleError::ReadFailed {
        path: path.to_path_buf(),
        source,
    })
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<(), StageConsoleError> {
    std::fs::write(path, bytes).map_err(|source| StageConsoleError::WriteFailed {
        path: path.to_path_buf(),
        source,
    })
}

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

/// The Python `re.fullmatch(r'[0-9]+(?:\.[0-9]+)+', version)` predicate.
pub fn version_is_digits_and_dots(version: &str) -> bool {
    let mut components = version.split('.');
    let Some(first) = components.next() else {
        return false;
    };
    if first.is_empty() || !first.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let mut saw_dot = false;
    for part in components {
        saw_dot = true;
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
    }
    saw_dot
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true; // Python: `b'' in exe` is True.
    }
    if needle.len() > haystack.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// The G1 lockstep: refuse unless version and page bytes are in the binary,
/// then write the manifest and the bundle (in that order, as Python does).
pub fn lockstep(request: &LockstepRequest) -> Result<(), StageConsoleError> {
    if !request.exe.is_file() {
        return Err(refusal(format!(
            "no console binary at {}",
            py_path_display(&request.exe)
        )));
    }
    let exe = read_file(&request.exe)?;
    let version = &request.version;
    if !version_is_digits_and_dots(version) {
        return Err(refusal(format!(
            "version must be digits and dots: {version}"
        )));
    }
    if !contains_bytes(&exe, version.as_bytes()) {
        return Err(refusal(format!(
            "{} does not contain the string {} - was it built with SUMMRISE_BUILD_VERSION?",
            py_path_display(&request.exe),
            version
        )));
    }
    let files = page_bytes(&request.page_dir, request.icon.as_deref())?;
    // G1: a page file the binary does not embed is a page the running console
    // would never serve from its own build.
    for (name, data) in &files {
        if !contains_bytes(&exe, data) {
            return Err(refusal(format!(
                "page {name} is not embedded in {}; the page and the binary are different builds",
                py_path_display(&request.exe)
            )));
        }
    }
    let exe_name = py_path_name(&request.exe.to_string_lossy());
    let manifest = manifest_json(&exe_name, &exe, version, &files);
    write_file(&request.manifest, manifest.as_bytes())?;
    let bundle = gzip_bytes(&tar_bytes(&files))?;
    write_file(&request.bundle, &bundle)?;
    Ok(())
}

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
    fn version_predicate_matches_fullmatch() {
        for good in ["1.2", "2.0.50", "0.0.0.1", "01.002"] {
            assert!(version_is_digits_and_dots(good), "{good}");
        }
        for bad in [
            "", "1", "1.", ".1", "1..2", "1.2.x", "1.2 ", " 1.2", "1,2", "１.２",
        ] {
            assert!(!version_is_digits_and_dots(bad), "{bad}");
        }
    }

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
