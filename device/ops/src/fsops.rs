//! The file and directory primitives (`file read|hash|tail|stat|rm`, `fs list|rm`) and the tree
//! counters `inspect` uses. Plain `std::fs`; nothing here is Windows-specific, so the Linux build
//! tests and runs these directly.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use base64::Engine as _;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::error::{ok, CliError, CliResult};

pub const DEFAULT_READ_LIMIT: u64 = 65_536;
pub const MAX_READ_LIMIT: u64 = 1_048_576;
pub const DEFAULT_TAIL_BYTES: u64 = 8_192;
pub const MAX_TAIL_BYTES: u64 = 1_048_576;

/// The data-root key files the release scripts check (`inspect`'s `key_files`).
pub const KEY_FILES: &[&str] = &[
    "token",
    "identity.key",
    "console.json",
    "console-token.json",
    "device.port",
    "state.json",
    "record.db",
    "events.jsonl",
    "runs.jsonl",
    "group-hostless\\v1\\ledger.json",
    "group-hostless\\v1\\node.json",
    "group-hostless\\v1\\presence.json",
];

fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Map an `io::Error` to the stable exit codes: a missing path is a refusal (3), anything else is an
/// OS failure (4).
fn io_error(action: &str, path: &Path, error: io::Error) -> CliError {
    let message = format!("{action} {}: {error}", path.display());
    if error.kind() == io::ErrorKind::NotFound {
        CliError::refused("not_found", message)
    } else {
        CliError::failure("io_error", message)
    }
}

fn modified_ms(metadata: &fs::Metadata) -> Option<u64> {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as u64)
}

/// SHA-256 and length of a file, streamed in 64 KiB chunks.
pub fn hash_file_sha256(path: &Path) -> io::Result<(String, u64)> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        total += read as u64;
    }
    Ok((hex_lower(&hasher.finalize()), total))
}

/// Lowercase hex for a byte slice (SHA-256 digests, certificate thumbprints, pins).
pub fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Validate a SHA-256 pin: 64 hexadecimal characters. Returns the lowercase form.
pub fn parse_sha256_pin(pin: &str) -> Result<String, CliError> {
    let trimmed = pin.trim();
    if trimmed.len() != 64 || !trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(CliError::usage(
            "invalid_sha256",
            format!("--sha256 must be 64 hexadecimal characters, got {:?}", pin),
        ));
    }
    Ok(trimmed.to_ascii_lowercase())
}

/// `file read --path PATH [--offset N] [--limit N] [--base64]`.
pub fn read(path: &Path, offset: u64, limit: u64, base64: bool) -> CliResult<Value> {
    let limit = limit.min(MAX_READ_LIMIT);
    let metadata = fs::symlink_metadata(path).map_err(|error| io_error("read", path, error))?;
    if metadata.is_dir() {
        return Err(CliError::refused(
            "is_directory",
            format!("{} is a directory, not a file", path.display()),
        ));
    }
    let total_bytes = metadata.len();
    let start = offset.min(total_bytes);
    let mut file = File::open(path).map_err(|error| io_error("read", path, error))?;
    file.seek(SeekFrom::Start(start))
        .map_err(|error| io_error("read", path, error))?;
    let mut chunk = Vec::new();
    let mut remaining = limit.min(total_bytes - start);
    let mut buffer = vec![0u8; 64 * 1024];
    while remaining > 0 {
        let want = remaining.min(buffer.len() as u64) as usize;
        let read = file
            .read(&mut buffer[..want])
            .map_err(|error| io_error("read", path, error))?;
        if read == 0 {
            break;
        }
        chunk.extend_from_slice(&buffer[..read]);
        remaining -= read as u64;
    }
    let bytes = chunk.len() as u64;
    let truncated = start.saturating_add(bytes) < total_bytes;
    let mut document = Map::new();
    document.insert("path".into(), json!(path_string(path)));
    document.insert("offset".into(), json!(start));
    document.insert("bytes".into(), json!(bytes));
    document.insert("total_bytes".into(), json!(total_bytes));
    document.insert("truncated".into(), json!(truncated));
    if base64 {
        document.insert(
            "base64".into(),
            json!(base64::engine::general_purpose::STANDARD.encode(&chunk)),
        );
    } else {
        document.insert(
            "text".into(),
            json!(String::from_utf8_lossy(&chunk).into_owned()),
        );
    }
    Ok(ok(Value::Object(document)))
}

/// `file hash --path PATH`.
pub fn hash(path: &Path) -> CliResult<Value> {
    match hash_file_sha256(path) {
        Ok((sha256, bytes)) => Ok(ok(json!({
            "path": path_string(path),
            "sha256": sha256,
            "bytes": bytes,
        }))),
        Err(error) => Err(io_error("hash", path, error)),
    }
}

/// `file tail --path PATH [--bytes N]`.
pub fn tail(path: &Path, bytes: u64) -> CliResult<Value> {
    let bytes = bytes.clamp(1, MAX_TAIL_BYTES);
    let metadata = fs::symlink_metadata(path).map_err(|error| io_error("tail", path, error))?;
    if metadata.is_dir() {
        return Err(CliError::refused(
            "is_directory",
            format!("{} is a directory, not a file", path.display()),
        ));
    }
    let total_bytes = metadata.len();
    let start = total_bytes.saturating_sub(bytes);
    let mut file = File::open(path).map_err(|error| io_error("tail", path, error))?;
    file.seek(SeekFrom::Start(start))
        .map_err(|error| io_error("tail", path, error))?;
    let mut chunk = Vec::new();
    file.read_to_end(&mut chunk)
        .map_err(|error| io_error("tail", path, error))?;
    Ok(ok(json!({
        "path": path_string(path),
        "text": String::from_utf8_lossy(&chunk).into_owned(),
        "bytes": chunk.len(),
        "total_bytes": total_bytes,
        "bytes_truncated": total_bytes > bytes,
    })))
}

/// `file stat --path PATH`; exit 0 even when the path is absent (`exists:false`).
pub fn stat(path: &Path) -> CliResult<Value> {
    match fs::metadata(path) {
        Ok(metadata) => {
            let mut document = Map::new();
            document.insert("path".into(), json!(path_string(path)));
            document.insert("exists".into(), json!(true));
            document.insert("is_dir".into(), json!(metadata.is_dir()));
            if !metadata.is_dir() {
                document.insert("bytes".into(), json!(metadata.len()));
            }
            if let Some(modified) = modified_ms(&metadata) {
                document.insert("modified_ms".into(), json!(modified));
            }
            Ok(ok(Value::Object(document)))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(ok(json!({
            "path": path_string(path),
            "exists": false,
            "is_dir": false,
        }))),
        Err(error) => Err(io_error("stat", path, error)),
    }
}

/// `file rm` / `fs rm`; `--if-present` makes an absent path a successful no-op.
pub fn remove(path: &Path, recursive: bool, if_present: bool) -> CliResult<Value> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if if_present {
                return Ok(ok(json!({
                    "path": path_string(path),
                    "removed": false,
                })));
            }
            return Err(CliError::refused(
                "not_found",
                format!("{} does not exist", path.display()),
            ));
        }
        Err(error) => return Err(io_error("remove", path, error)),
    };
    let result = if metadata.is_dir() {
        if recursive {
            fs::remove_dir_all(path)
        } else {
            fs::remove_dir(path)
        }
    } else {
        fs::remove_file(path)
    };
    match result {
        Ok(()) => Ok(ok(json!({
            "path": path_string(path),
            "removed": true,
        }))),
        Err(error) => Err(io_error("remove", path, error)),
    }
}

fn entry_value(path: &Path, metadata: &fs::Metadata) -> Value {
    let mut entry = Map::new();
    entry.insert(
        "name".into(),
        json!(path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()),
    );
    entry.insert("path".into(), json!(path_string(path)));
    entry.insert("is_dir".into(), json!(metadata.is_dir()));
    entry.insert("symlink".into(), json!(metadata.file_type().is_symlink()));
    if !metadata.is_dir() {
        entry.insert("bytes".into(), json!(metadata.len()));
    }
    if let Some(modified) = modified_ms(metadata) {
        entry.insert("modified_ms".into(), json!(modified));
    }
    Value::Object(entry)
}

struct ListWalk<'a> {
    recursive: bool,
    entries: &'a mut Vec<Value>,
    files: u64,
    dirs: u64,
    bytes: u64,
}

fn walk(dir: &Path, state: &mut ListWalk<'_>) -> io::Result<()> {
    let mut children: Vec<PathBuf> = fs::read_dir(dir)?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .collect();
    children.sort_by(|a, b| {
        let a = a.file_name().map(|n| n.to_string_lossy().to_lowercase());
        let b = b.file_name().map(|n| n.to_string_lossy().to_lowercase());
        a.cmp(&b)
    });
    for child in children {
        let metadata = fs::symlink_metadata(&child)?;
        if metadata.is_dir() {
            state.dirs += 1;
            state.entries.push(entry_value(&child, &metadata));
            if state.recursive {
                walk(&child, state)?;
            }
        } else {
            state.files += 1;
            state.bytes += metadata.len();
            state.entries.push(entry_value(&child, &metadata));
        }
    }
    Ok(())
}

/// `fs list --path PATH [--recursive] [--counts-only]`. Nothing is filtered: hidden items are
/// listed and counted, symlinks are reported but never followed (no directory loops).
pub fn list(path: &Path, recursive: bool, counts_only: bool) -> CliResult<Value> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(CliError::refused(
                "not_found",
                format!("{} does not exist", path.display()),
            ));
        }
        Err(error) => return Err(io_error("list", path, error)),
    };
    if !metadata.is_dir() {
        return Err(CliError::failure(
            "not_a_directory",
            format!("{} is not a directory", path.display()),
        ));
    }
    let mut entries = Vec::new();
    let mut state = ListWalk {
        recursive,
        entries: &mut entries,
        files: 0,
        dirs: 0,
        bytes: 0,
    };
    walk(path, &mut state).map_err(|error| io_error("list", path, error))?;
    let files = state.files;
    let dirs = state.dirs;
    let bytes = state.bytes;
    let mut document = Map::new();
    document.insert("path".into(), json!(path_string(path)));
    document.insert("files".into(), json!(files));
    document.insert("dirs".into(), json!(dirs));
    document.insert("bytes".into(), json!(bytes));
    if !counts_only {
        document.insert("entries".into(), json!(entries));
    }
    Ok(ok(Value::Object(document)))
}

/// The `inspect` data-root counters. `core_files` excludes any file whose first component under the
/// data root is `chrome-profile`; `workspace_files` counts files under `workspace` (and, as the
/// old PowerShell script did, `core_files` still includes them).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct DataCounts {
    pub files: u64,
    pub bytes: u64,
    pub core_files: u64,
    pub core_bytes: u64,
    pub workspace_files: u64,
}

fn data_walk(root: &Path, dir: &Path, counts: &mut DataCounts) {
    let Ok(children) = fs::read_dir(dir) else {
        return;
    };
    for child in children.filter_map(|entry| entry.ok()) {
        let path = child.path();
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.is_dir() {
            data_walk(root, &path, counts);
            continue;
        }
        counts.files += 1;
        counts.bytes += metadata.len();
        let first = path
            .strip_prefix(root)
            .ok()
            .and_then(|relative| relative.components().next())
            .map(|component| component.as_os_str().to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if first != "chrome-profile" {
            counts.core_files += 1;
            counts.core_bytes += metadata.len();
        }
        if first == "workspace" {
            counts.workspace_files += 1;
        }
    }
}

/// Count files/bytes under a data root, with the `chrome-profile` and `workspace` splits.
pub fn data_counts(root: &Path) -> DataCounts {
    let mut counts = DataCounts::default();
    if root.is_dir() {
        data_walk(root, root, &mut counts);
    }
    counts
}

/// `key_files`: whether each data-root key path exists.
pub fn key_files(data_root: &Path) -> Map<String, Value> {
    let mut map = Map::new();
    for key in KEY_FILES {
        let mut path = data_root.to_path_buf();
        for part in key.split('\\') {
            path.push(part);
        }
        map.insert((*key).to_owned(), json!(path.exists()));
    }
    map
}

/// `--setup PATH`: exists, and when it exists its bytes and SHA-256.
pub fn setup_info(path: &Path) -> Value {
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => match hash_file_sha256(path) {
            Ok((sha256, bytes)) => json!({
                "path": path_string(path),
                "exists": true,
                "sha256": sha256,
                "bytes": bytes,
            }),
            Err(error) => json!({
                "path": path_string(path),
                "exists": true,
                "error": format!("cannot hash {}: {error}", path.display()),
            }),
        },
        Ok(_) => json!({ "path": path_string(path), "exists": false }),
        Err(_) => json!({ "path": path_string(path), "exists": false }),
    }
}

/// Write bytes to `path` atomically: a sibling temporary file, flush/sync, then rename over the
/// target (on Windows `std::fs::rename` is `MoveFileExW(..., MOVEFILE_REPLACE_EXISTING)`).
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "result.json".to_owned());
    let temp_name = format!(".{file_name}.tmp-{}", std::process::id());
    let temp = match parent {
        Some(parent) => parent.join(&temp_name),
        None => PathBuf::from(&temp_name),
    };
    let write_result = (|| -> io::Result<()> {
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&temp)?;
        file.write_all(bytes)?;
        file.flush()?;
        let _ = file.sync_all();
        Ok(())
    })();
    if let Err(error) = write_result {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    Ok(())
}

/// Write JSON atomically to `path` (compact + newline, like stdout).
pub fn write_json_atomic(path: &Path, document: &Value) -> io::Result<()> {
    let mut text = serde_json::to_string(document).unwrap_or_else(|_| "{}".to_owned());
    text.push('\n');
    write_atomic(path, text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> TempDir {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "summrise-ops-fs-{}-{}-{tag}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            TempDir(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn pin_must_be_64_hex_and_is_lowercased() {
        let upper = "A".repeat(64);
        assert_eq!(parse_sha256_pin(&upper).unwrap(), "a".repeat(64));
        assert_eq!(parse_sha256_pin("abc").unwrap_err().exit, 2);
        assert_eq!(parse_sha256_pin(&"g".repeat(64)).unwrap_err().exit, 2);
    }

    #[test]
    fn read_is_chunked_and_reports_truncation() {
        let dir = TempDir::new("read");
        let file = dir.0.join("data.txt");
        fs::write(&file, b"0123456789").unwrap();
        let all = read(&file, 0, 65_536, false).unwrap();
        assert_eq!(all["ok"], json!(true));
        assert_eq!(all["bytes"], json!(10));
        assert_eq!(all["total_bytes"], json!(10));
        assert_eq!(all["text"], json!("0123456789"));
        assert_eq!(all["truncated"], json!(false));

        let chunk = read(&file, 3, 4, false).unwrap();
        assert_eq!(chunk["offset"], json!(3));
        assert_eq!(chunk["bytes"], json!(4));
        assert_eq!(chunk["text"], json!("3456"));
        assert_eq!(chunk["truncated"], json!(true));

        let tail = read(&file, 8, 100, false).unwrap();
        assert_eq!(tail["text"], json!("89"));
        assert_eq!(tail["truncated"], json!(false));

        let b64 = read(&file, 0, 3, true).unwrap();
        assert_eq!(b64["base64"], json!("MDEy"));
        assert!(b64.get("text").is_none());
    }

    #[test]
    fn missing_read_is_refused_and_stat_is_ok() {
        let dir = TempDir::new("missing");
        let file = dir.0.join("nope");
        assert_eq!(read(&file, 0, 10, false).unwrap_err().exit, 3);
        assert_eq!(hash(&file).unwrap_err().exit, 3);
        assert_eq!(tail(&file, 10).unwrap_err().exit, 3);
        let stat_result = stat(&file).unwrap();
        assert_eq!(stat_result["ok"], json!(true));
        assert_eq!(stat_result["exists"], json!(false));
        assert_eq!(stat_result["is_dir"], json!(false));
    }

    #[test]
    fn hash_known_bytes() {
        let dir = TempDir::new("hash");
        let file = dir.0.join("f");
        fs::write(&file, b"abc").unwrap();
        let result = hash(&file).unwrap();
        assert_eq!(
            result["sha256"],
            json!("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        assert_eq!(result["bytes"], json!(3));
    }

    #[test]
    fn tail_reports_truncation() {
        let dir = TempDir::new("tail");
        let file = dir.0.join("f");
        fs::write(&file, b"abcdefghij").unwrap();
        let result = tail(&file, 3).unwrap();
        assert_eq!(result["text"], json!("hij"));
        assert_eq!(result["bytes_truncated"], json!(true));
        assert_eq!(result["bytes"], json!(3));
        let whole = tail(&file, 100).unwrap();
        assert_eq!(whole["text"], json!("abcdefghij"));
        assert_eq!(whole["bytes_truncated"], json!(false));
    }

    #[test]
    fn remove_honours_if_present_and_recursive() {
        let dir = TempDir::new("rm");
        let file = dir.0.join("f");
        fs::write(&file, b"x").unwrap();
        assert_eq!(remove(&file, false, false).unwrap()["removed"], json!(true));
        let absent = remove(&file, false, true).unwrap();
        assert_eq!(absent["removed"], json!(false));
        assert_eq!(remove(&file, false, false).unwrap_err().exit, 3);

        let tree = dir.0.join("tree");
        fs::create_dir_all(tree.join("sub")).unwrap();
        fs::write(tree.join("sub").join("x"), b"x").unwrap();
        assert_eq!(remove(&tree, false, false).unwrap_err().exit, 4);
        assert_eq!(remove(&tree, true, false).unwrap()["removed"], json!(true));
        assert!(!tree.exists());
    }

    #[test]
    fn list_counts_recursively_and_skips_nothing() {
        let dir = TempDir::new("list");
        let root = dir.0.join("root");
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::create_dir_all(root.join(".hidden")).unwrap();
        fs::write(root.join("a.txt"), b"12345").unwrap();
        fs::write(root.join(".hidden").join("b.txt"), b"123").unwrap();
        fs::write(root.join("sub").join("c.txt"), b"1").unwrap();

        let flat = list(&root, false, false).unwrap();
        assert_eq!(flat["files"], json!(1));
        assert_eq!(flat["dirs"], json!(2));
        assert_eq!(flat["bytes"], json!(5));
        assert_eq!(flat["entries"].as_array().unwrap().len(), 3);

        let deep = list(&root, true, false).unwrap();
        assert_eq!(deep["files"], json!(3));
        assert_eq!(deep["dirs"], json!(2));
        assert_eq!(deep["bytes"], json!(9));
        assert_eq!(deep["entries"].as_array().unwrap().len(), 5);

        let counts = list(&root, true, true).unwrap();
        assert_eq!(counts["files"], json!(3));
        assert!(counts.get("entries").is_none());
    }

    #[test]
    fn data_counts_split_chrome_profile_and_workspace() {
        let dir = TempDir::new("data");
        let data = dir.0.join("data");
        fs::create_dir_all(data.join("chrome-profile").join("default")).unwrap();
        fs::create_dir_all(data.join("workspace").join("w")).unwrap();
        fs::create_dir_all(data.join("group-hostless").join("v1")).unwrap();
        fs::write(
            data.join("chrome-profile").join("default").join("cache"),
            b"1234567890",
        )
        .unwrap();
        fs::write(data.join("workspace").join("w").join("a.txt"), b"12").unwrap();
        fs::write(data.join("state.json"), b"{}").unwrap();
        fs::write(
            data.join("group-hostless").join("v1").join("ledger.json"),
            b"[]",
        )
        .unwrap();

        let counts = data_counts(&data);
        assert_eq!(counts.files, 4);
        assert_eq!(counts.bytes, 10 + 2 + 2 + 2);
        assert_eq!(counts.core_files, 3);
        assert_eq!(counts.core_bytes, 2 + 2 + 2);
        assert_eq!(counts.workspace_files, 1);

        let keys = key_files(&data);
        assert_eq!(keys["state.json"], json!(true));
        assert_eq!(keys["group-hostless\\v1\\ledger.json"], json!(true));
        assert_eq!(keys["token"], json!(false));
        assert_eq!(keys.len(), KEY_FILES.len());
    }

    #[test]
    fn atomic_json_write_replaces_existing() {
        let dir = TempDir::new("atomic");
        let target = dir.0.join("result.json");
        fs::write(&target, "old").unwrap();
        write_json_atomic(&target, &json!({"ok": true, "n": 1})).unwrap();
        let text = fs::read_to_string(&target).unwrap();
        assert_eq!(text, "{\"n\":1,\"ok\":true}\n");
        // No temporary file left behind.
        let leftovers: Vec<_> = fs::read_dir(&dir.0)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(leftovers, vec!["result.json".to_owned()]);
    }
}
