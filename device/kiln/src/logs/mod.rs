//! Append-only build logs with bounded, redacted reads.

mod cap;
mod page;
mod redact;

pub(crate) use self::cap::{stream_into_log, LogCap, MAX_BUILD_LOG_BYTES};
pub use self::page::LogPage;
pub(crate) use self::page::{open_log, read_page};
pub(crate) use self::redact::redact_page;
pub use self::redact::{
    is_secret_key, redact_assignments, redact_bare_tokens, redact_json_value, redact_secret_shapes,
    redact_value_or_key, redact_values, SECRET_PREFIXES,
};

pub(crate) const DEFAULT_LIMIT: usize = 64 * 1024;
pub(crate) const MAX_LIMIT: usize = 256 * 1024;
const MAX_LINE_BYTES: usize = 4 * 1024;

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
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
