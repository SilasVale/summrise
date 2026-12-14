//! File records and source pins: `release_bundle/records.rs`.
//!
//! Split from `release_bundle.rs`: the bodies are unchanged and the parent re-exports
//! `record` plus the helpers the layout, metadata, tooling, verify, stage and authority
//! code reads.

use super::*;

pub(super) fn base_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn is_regular_non_symlink(path: &Path) -> bool {
    path.symlink_metadata()
        .map(|m| m.file_type().is_file())
        .unwrap_or(false)
}

pub(super) fn is_symlink(path: &Path) -> bool {
    path.symlink_metadata()
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

fn hash_file(path: &Path) -> Result<Record> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut size: u64 = 0;
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        size += n as u64;
    }
    Ok(Record {
        sha256: hex_lower(&hasher.finalize()),
        bytes: size,
    })
}

fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Python `record()`: stream a regular, non-symlink file; refuse anything else by basename.
pub fn record(path: &Path) -> Result<Record> {
    require(
        is_regular_non_symlink(path),
        format!("not a regular file: {}", base_name(path)),
    )?;
    hash_file(path)
}

pub(super) fn cli_pin(path: &Path) -> Result<Record> {
    require(
        path.is_file(),
        format!("the trusted CLI is not a regular file: {}", base_name(path)),
    )?;
    hash_file(path)
}

pub(super) fn source_pins(root: &Path) -> Result<BTreeMap<String, String>> {
    let mut pins = BTreeMap::new();
    for name in RELEASE_SOURCE_FILES {
        let path = root.join(name);
        require(
            is_regular_non_symlink(&path),
            format!("release source pin is missing: {name}"),
        )?;
        pins.insert(name.to_string(), record(&path)?.sha256);
    }
    let lock = root
        .parent()
        .unwrap_or_else(|| Path::new("/"))
        .join("Cargo.lock");
    require(
        is_regular_non_symlink(&lock),
        "release source pin is missing: Cargo.lock",
    )?;
    pins.insert("Cargo.lock".to_string(), record(&lock)?.sha256);
    Ok(pins)
}
