//! Append-only build logs with bounded, redacted reads.

use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::cli::{CliError, CliResult};

pub(crate) const DEFAULT_LIMIT: usize = 64 * 1024;
pub(crate) const MAX_LIMIT: usize = 256 * 1024;
const MAX_LINE_BYTES: usize = 4 * 1024;
/// Hard cap on a single job's build log. Kept in `logs.rs` (rather than the
/// contract-repair `envelope.rs`) because this branch is based on `ea67b09f`,
/// which predates that file; it is the single source of truth here.
pub(crate) const MAX_BUILD_LOG_BYTES: usize = 8 * 1024 * 1024;
const TRUNCATION_MARKER: &str = "{\"event\":\"log_truncated\",\"cap_bytes\":8388608}";
const MARKER_RESERVE: usize = TRUNCATION_MARKER.len() + 1;

/// Credential-shaped prefixes, longest first so a broader prefix is tried before
/// a shorter one it contains. Shared by the CLI log and MCP payload redactors;
/// matching is literal (`starts_with`), never a regex.
pub const SECRET_PREFIXES: &[&str] = &[
    "authorization:",
    "credential=",
    "password=",
    "api_key=",
    "passwd=",
    "secret=",
    "apikey=",
    "token=",
    "home=",
    "root=",
    "path=",
    "key=",
    "dir=",
];

/// One bounded page of log lines, paired with the byte offset for the next read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogPage {
    pub rows: Vec<String>,
    pub next_cursor: u64,
    pub truncated: bool,
    /// True when the whole log hit its 8 MiB cap. Set on every page from the
    /// job's sidecar, independent of this page's own `truncated` flag.
    pub cap_reached: bool,
}

fn empty_page(cursor: u64) -> LogPage {
    LogPage {
        rows: Vec::new(),
        next_cursor: cursor,
        truncated: false,
        cap_reached: false,
    }
}

/// Opens the append-only log with owner-only permissions.
pub(crate) fn open_log(path: &Path) -> CliResult<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    options.mode(0o600);
    options
        .open(path)
        .map_err(|_| CliError::new("io", "build log is unavailable"))
}

/// The one shared pattern redactor used by the CLI log boundary (`redact_page`
/// via `redact`) and by the MCP payload/key boundary (`redact_value_or_key`).
/// Configured secret values are applied separately by `redact_values`, longest
/// match first. `bare_tokens` is off only for MCP string values, where an opaque
/// 33-character job id is a legitimate identifier rather than a credential.
/// The input is never echoed in a refusal sentence.
pub fn redact_secret_shapes(text: &str, bare_tokens: bool) -> String {
    let text = redact_private_key(text);
    let text = redact_authorization(&text);
    let text = redact_assignments(&text);
    if bare_tokens {
        redact_bare_tokens(&text)
    } else {
        text
    }
}

/// Redacts one bounded log line before it is written or returned.
pub(crate) fn redact(line: &[u8]) -> String {
    let truncated = if line.len() > MAX_LINE_BYTES {
        &line[..MAX_LINE_BYTES]
    } else {
        line
    };
    let text = String::from_utf8_lossy(truncated).replace('\n', "");
    redact_secret_shapes(&text, true)
}

/// Replaces configured secret values literally, before the pattern chain runs.
/// Values of at least four bytes are matched anywhere in the line; shorter
/// values must be a whole whitespace-delimited token so a value like `"a"`
/// cannot eat every `a` in a log. Longest values are applied first so a short
/// secret cannot shadow a longer one.
pub fn redact_values(text: &str, values: &[String]) -> String {
    let mut ordered: Vec<&String> = values
        .iter()
        .filter(|value| !value.is_empty() && value.as_str() != "[REDACTED]")
        .collect();
    // `sort_by_key` is stable, so equal-length secrets keep their input order.
    ordered.sort_by_key(|value| std::cmp::Reverse(value.len()));
    let mut output = text.to_owned();
    for value in ordered {
        // A whitespace-bearing value can never be a single whitespace-delimited
        // token, so match it literally even when it is only 1-3 bytes long.
        if value.len() >= 4 || value.chars().any(char::is_whitespace) {
            output = output.replace(value.as_str(), "[REDACTED]");
        } else {
            output = replace_exact_tokens(&output, value.as_str());
        }
    }
    output
}

fn replace_exact_tokens(text: &str, value: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find(value) {
        let end = index + value.len();
        let starts_token = index == 0
            || rest[..index]
                .chars()
                .next_back()
                .is_some_and(char::is_whitespace);
        let ends_token =
            end == rest.len() || rest[end..].chars().next().is_some_and(char::is_whitespace);
        if starts_token && ends_token {
            output.push_str(&rest[..index]);
            output.push_str("[REDACTED]");
        } else {
            output.push_str(&rest[..end]);
        }
        rest = &rest[end..];
    }
    output.push_str(rest);
    output
}

/// Applies the value-aware layer first, then the ordinary pattern redactor so
/// token/PEM/assignment rules still fire on the remaining text.
pub(crate) fn redact_page(page: &mut LogPage, values: &[String]) {
    for row in &mut page.rows {
        let valued = redact_values(row, values);
        *row = redact(valued.as_bytes());
    }
}

/// Redacts one untrusted string that reaches MCP as a JSON object key or a bare
/// value. Configured secrets are substituted literally, longest match first,
/// then the shared shape rules run, then a whole-string test collapses anything
/// that is itself credential-shaped to `[REDACTED]` (a `token=`/`key=`/`secret=`/
/// `password=` prefix or a secret-key word). Over-redaction is preferred to
/// leaking a secret; the original text never appears in a refusal sentence.
pub fn redact_value_or_key(text: &str, values: &[String], bare_tokens: bool) -> String {
    let valued = redact_values(text, values);
    let shaped = redact_secret_shapes(&valued, bare_tokens);
    let lowered = shaped.to_ascii_lowercase();
    if is_secret_key(&shaped)
        || SECRET_PREFIXES
            .iter()
            .any(|prefix| lowered.starts_with(prefix))
    {
        return "[REDACTED]".to_owned();
    }
    shaped
}

/// Recursive string redactor for a JSON envelope at the CLI boundary. Numeric
/// and boolean fields (cursors, flags) are untouched by design.
pub fn redact_json_value(value: &mut serde_json::Value, values: &[String]) {
    match value {
        serde_json::Value::String(text) => *text = redact_values(text, values),
        serde_json::Value::Array(items) => {
            for item in items {
                redact_json_value(item, values);
            }
        }
        serde_json::Value::Object(fields) => {
            for field in fields.values_mut() {
                redact_json_value(field, values);
            }
        }
        _ => {}
    }
}

/// Replaces standalone credential-shaped tokens: long opaque runs of URL-safe
/// characters that carry both letters and digits. Short words and ordinary
/// JSON text are left alone; over-redaction is preferred to leaking a token.
pub fn redact_bare_tokens(text: &str) -> String {
    const MIN_TOKEN: usize = 32;
    let mut output = String::with_capacity(text.len());
    let mut pending = String::new();
    for character in text.chars() {
        let token_char = character.is_ascii_alphanumeric() || character == '_' || character == '-';
        if token_char {
            pending.push(character);
            continue;
        }
        flush_token(&mut output, &mut pending, MIN_TOKEN);
        output.push(character);
    }
    flush_token(&mut output, &mut pending, MIN_TOKEN);
    output
}

fn flush_token(output: &mut String, pending: &mut String, minimum: usize) {
    if pending.is_empty() {
        return;
    }
    let letters = pending.bytes().any(|byte| byte.is_ascii_alphabetic());
    let digits = pending.bytes().any(|byte| byte.is_ascii_digit());
    if pending.len() >= minimum && letters && digits {
        output.push_str("[REDACTED]");
    } else {
        output.push_str(pending);
    }
    pending.clear();
}

fn redact_private_key(text: &str) -> String {
    let marker = "-----BEGIN ";
    let Some(start) = text.find(marker) else {
        return text.to_owned();
    };
    let tail = &text[start + marker.len()..];
    let Some(end) = tail.find("-----") else {
        return format!("{}[REDACTED]", &text[..start]);
    };
    let label = &tail[..end];
    if !(label.contains("PRIVATE KEY") || label.contains("KEY")) {
        return text.to_owned();
    }
    let after = &tail[end + 5..];
    let close = format!("-----END {label}-----");
    let remainder = after
        .find(&close)
        .map(|index| &after[index + close.len()..])
        .unwrap_or("");
    format!("{}[REDACTED]{}", &text[..start], remainder)
}

fn redact_authorization(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let Some(index) = lower.find("authorization:") else {
        return text.to_owned();
    };
    let after = &text[index + "authorization:".len()..];
    let trimmed = after.trim_start();
    if !trimmed.to_ascii_lowercase().starts_with("bearer ") {
        return text.to_owned();
    }
    let consumed = after.len() - trimmed.len() + "bearer ".len();
    let rest = &after[consumed..];
    let token_len = rest
        .find(|c: char| c.is_whitespace() || c == ',' || c == ';')
        .unwrap_or(rest.len());
    format!(
        "{}Authorization: Bearer [REDACTED]{}",
        &text[..index],
        &rest[token_len..]
    )
}

pub fn redact_assignments(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(equal) = rest.find('=') {
        let key_start = rest[..equal]
            .rfind(|c: char| c.is_whitespace() || c == ',' || c == ';')
            .map(|index| index + 1)
            .unwrap_or(0);
        let key = &rest[key_start..equal];
        output.push_str(&rest[..key_start]);
        if is_secret_key(key) {
            output.push_str(key);
            output.push_str("=[REDACTED]");
        } else {
            output.push_str(key);
            output.push('=');
        }
        let after = &rest[equal + 1..];
        let value_end = after
            .find(|c: char| c.is_whitespace() || c == ',' || c == ';')
            .unwrap_or(after.len());
        if !is_secret_key(key) {
            output.push_str(&after[..value_end]);
        }
        rest = &after[value_end..];
    }
    output.push_str(rest);
    output
}

pub fn is_secret_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    ["PASSWORD", "SECRET", "TOKEN", "KEY"]
        .iter()
        .any(|word| upper.contains(word))
}

/// Reads one capped page from a byte cursor, returning only complete lines.
/// Memory is O(page): the file is opened, seeked to `cursor`, and only a
/// `limit + one line` window is read — never the whole (possibly 8 MiB) file.
pub(crate) fn read_page(path: &Path, cursor: u64, requested: Option<usize>) -> CliResult<LogPage> {
    let limit = requested.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(empty_page(cursor))
        }
        Err(_) => return Err(CliError::new("io", "build log is unavailable")),
    };
    if file.seek(SeekFrom::Start(cursor)).is_err() {
        return Err(CliError::new("io", "build log is unavailable"));
    }
    let window = (limit + MAX_LINE_BYTES + 1) as u64;
    let mut bytes = Vec::new();
    if file.take(window).read_to_end(&mut bytes).is_err() {
        return Err(CliError::new("io", "build log is unavailable"));
    }
    if bytes.is_empty() {
        return Ok(empty_page(cursor));
    }
    let mut rows = Vec::new();
    let mut consumed = 0usize;
    let mut truncated = false;
    while consumed < bytes.len() {
        let Some(newline) = bytes[consumed..].iter().position(|byte| *byte == b'\n') else {
            truncated = true;
            break;
        };
        let line_bytes = &bytes[consumed..consumed + newline];
        let rendered = redact(line_bytes);
        if !rows.is_empty() && consumed + newline + 1 > limit {
            truncated = true;
            break;
        }
        consumed += newline + 1;
        rows.push(rendered);
    }
    Ok(LogPage {
        rows,
        next_cursor: cursor.saturating_add(consumed as u64),
        truncated,
        cap_reached: false,
    })
}

#[derive(Default)]
struct CapState {
    written: usize,
    marker_written: bool,
}

/// Shared cap accounting for the stdout and stderr streams of one job. Both
/// streams append to the same file through independent handles, so the state
/// (and the single-write discipline) is shared behind a mutex.
#[derive(Clone)]
pub(crate) struct LogCap {
    cap: usize,
    state: Arc<Mutex<CapState>>,
    sidecar: Option<Arc<PathBuf>>,
    /// Configured secret values resolved when the job was authorized. Shared
    /// behind an `Arc` so cloning the cap for the stderr stream does not copy
    /// the values into a second heap allocation.
    values: Arc<Vec<String>>,
}

impl LogCap {
    pub(crate) fn new(cap: usize, sidecar: Option<PathBuf>, values: Vec<String>) -> Self {
        Self {
            cap,
            state: Arc::new(Mutex::new(CapState::default())),
            sidecar: sidecar.map(Arc::new),
            values: Arc::new(values),
        }
    }

    /// Appends one redacted, newline-terminated line unless it would exceed
    /// the cap. Once the cap is reached, writes one typed marker line and
    /// never appends content again; `log.truncated` records that fact.
    fn append_line(&self, file: &mut fs::File, bytes: &[u8]) {
        // Value-aware redaction runs first so a short configured secret can
        // never reach the raw file; `redact` then applies the unchanged 4 KiB
        // per-line cut and the pattern chain before anything is counted.
        let valued = redact_values(String::from_utf8_lossy(bytes).as_ref(), &self.values);
        let line = redact(valued.as_bytes()).into_bytes();
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if state.marker_written {
            return;
        }
        let needed = line.len().saturating_add(1).saturating_add(MARKER_RESERVE);
        if state.written.saturating_add(needed) <= self.cap {
            let mut full = line;
            full.push(b'\n');
            // One write keeps concurrent stdout/stderr streams from
            // interleaving fragments of different lines in the shared log.
            let _ = file.write_all(&full);
            let _ = file.flush();
            state.written = state.written.saturating_add(full.len());
        } else {
            let marker = format!("{TRUNCATION_MARKER}\n");
            let _ = file.write_all(marker.as_bytes());
            let _ = file.flush();
            state.written = state.written.saturating_add(marker.len());
            state.marker_written = true;
            if let Some(path) = &self.sidecar {
                // create_new is atomic: presence means "capped", for any page.
                let _ = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(path.as_ref());
            }
        }
    }
}

/// Drains a reader into the log, splitting on newlines and bounding each line.
/// Complete lines are also returned so protocol events can be parsed by the
/// supervisor without re-reading the (possibly redacted) log file.
pub(crate) fn stream_into_log(
    mut reader: impl Read,
    file: &mut fs::File,
    cap: &LogCap,
) -> std::io::Result<Vec<String>> {
    let mut lines = Vec::new();
    let mut pending: Vec<u8> = Vec::with_capacity(MAX_LINE_BYTES + 1);
    let mut buffer = [0u8; 8192];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        for byte in buffer[..read].iter().copied() {
            if byte == b'\n' {
                lines.push(String::from_utf8_lossy(&pending).into_owned());
                cap.append_line(file, &pending);
                pending.clear();
            } else if pending.len() < MAX_LINE_BYTES {
                pending.push(byte);
            }
        }
    }
    if !pending.is_empty() {
        lines.push(String::from_utf8_lossy(&pending).into_owned());
        cap.append_line(file, &pending);
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    fn temp_log() -> (std::path::PathBuf, fs::File) {
        let path = std::env::temp_dir().join(format!(
            "kiln-logs-unit-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let file = open_log(&path).unwrap();
        (path, file)
    }

    #[test]
    fn redact_values_replaces_short_secret_everywhere() {
        let values = vec!["s3cr3t".to_owned()];
        assert_eq!(
            redact_values("use s3cr3t with s3cr3t", &values),
            "use [REDACTED] with [REDACTED]"
        );
    }

    #[test]
    fn redact_values_short_value_only_replaces_whole_token() {
        let values = vec!["a".to_owned()];
        assert_eq!(
            redact_values("a banana a ab a", &values),
            "[REDACTED] banana [REDACTED] ab [REDACTED]"
        );
    }

    #[test]
    fn redact_values_uses_longest_match_first() {
        let values = vec!["s3cr3t".to_owned(), "s3cr3tttt".to_owned()];
        assert_eq!(redact_values("s3cr3tttt", &values), "[REDACTED]");
    }

    /// A short configured secret must not shadow a longer one that contains
    /// it: the longest configured value is applied first, and reversing the
    /// caller's order cannot change the result. Pure string logic, no I/O and
    /// no platform-dependent helper.
    #[test]
    fn redact_values_longest_match_first_is_input_order_independent() {
        let mut values = vec!["s3cr3t".to_owned(), "s3cr3t-long-secret".to_owned()];
        let text = "xs3cr3t-long-secrety";
        assert_eq!(redact_values(text, &values), "x[REDACTED]y");
        values.reverse();
        assert_eq!(redact_values(text, &values), "x[REDACTED]y");
    }

    #[test]
    fn redact_values_skips_empty_and_marker_values() {
        let values = vec![String::new(), "[REDACTED]".to_owned()];
        assert_eq!(redact_values("plain text", &values), "plain text");
    }

    #[test]
    fn redact_values_matches_value_containing_whitespace() {
        let values = vec!["sh ort".to_owned()];
        assert_eq!(
            redact_values("key sh ort end", &values),
            "key [REDACTED] end"
        );
    }

    #[test]
    fn redact_values_short_whitespace_value_is_matched_as_substring() {
        let values = vec!["a b".to_owned()];
        assert_eq!(
            redact_values("x a b y a b", &values),
            "x [REDACTED] y [REDACTED]"
        );
    }

    #[test]
    fn redact_page_applies_values_then_pattern_rules_and_keeps_metadata() {
        let values = vec!["s3cr3t".to_owned()];
        let long_token = "abcdefghij0123456789abcdefghij0123456789";
        let mut page = LogPage {
            rows: vec![format!("s3cr3t {long_token}")],
            next_cursor: 99,
            truncated: true,
            cap_reached: true,
        };
        redact_page(&mut page, &values);
        assert_eq!(page.rows, vec!["[REDACTED] [REDACTED]"]);
        assert_eq!(page.next_cursor, 99);
        assert!(page.truncated);
        assert!(page.cap_reached);
    }

    #[test]
    fn capped_append_stops_at_cap_with_exactly_one_marker() {
        let (path, mut file) = temp_log();
        let cap = LogCap::new(256, None, Vec::new());
        for _ in 0..100 {
            cap.append_line(&mut file, "xxxxxxxx".as_bytes());
        }
        drop(file);
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.len() <= 256, "file stays at or below the cap");
        let marker = "\"event\":\"log_truncated\"";
        assert_eq!(text.matches(marker).count(), 1, "exactly one marker");
        let position = text.find(marker).unwrap();
        assert!(
            !text[position..].contains("xxxxxxxx"),
            "no content is appended after the marker"
        );
        let _ = fs::remove_file(path);
    }

    #[test]
    fn capped_append_cuts_long_line_before_counting_against_cap() {
        let (path, mut file) = temp_log();
        let cap = LogCap::new(4096 + 64, None, Vec::new());
        cap.append_line(&mut file, "y".repeat(5000).as_bytes());
        drop(file);
        let bytes = fs::read(&path).unwrap();
        assert_eq!(bytes.len(), 4097, "line is cut to 4 KiB plus newline");
        assert!(bytes[..4096].iter().all(|byte| *byte == b'y'));
        assert!(!String::from_utf8_lossy(&bytes).contains("log_truncated"));
        let _ = fs::remove_file(path);
    }

    #[test]
    fn capped_append_creates_sidecar_once_when_cap_reached() {
        let (path, mut file) = temp_log();
        let sidecar = path.with_extension("truncated");
        let cap = LogCap::new(64, Some(sidecar.clone()), Vec::new());
        for _ in 0..20 {
            cap.append_line(&mut file, "zzzzzzzzzz".as_bytes());
        }
        drop(file);
        assert!(sidecar.exists(), "sidecar marks the log as capped");
        let _ = fs::remove_file(path);
        let _ = fs::remove_file(sidecar);
    }

    #[test]
    fn read_page_seeks_to_cursor_without_whole_file_read() {
        let (path, file) = temp_log();
        drop(file);
        let mut text = String::new();
        for index in 0..200 {
            text.push_str(&format!("line-{index:05}\n"));
        }
        fs::write(&path, text).unwrap();
        let cursor = 100 * 11;
        let page = read_page(&path, cursor, Some(64)).unwrap();
        assert_eq!(page.rows.first().map(String::as_str), Some("line-00100"));
        assert_eq!(page.next_cursor, cursor + page.rows.len() as u64 * 11);
        assert!(page.truncated);
        let beyond = read_page(&path, 100_000, None).unwrap();
        assert!(beyond.rows.is_empty());
        assert_eq!(beyond.next_cursor, 100_000);
        let _ = fs::remove_file(path);
    }
}
