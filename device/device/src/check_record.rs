//! The hidden `--check-record` mode: verify the bus record a running build keeps and
//! print its facts.

/// `--check-record <dir>`: verify the record a running build keeps, and print its facts.
///
/// The release milestone asks that a deployed build's record be verified, not assumed. This mode is
/// that check: the same `record.db` the bus wrote, opened by the same crate, checked with SQLite's
/// own integrity check and reported as one JSON line (path, size, schema, sequence bounds, moments).
/// A missing record is a failure with exit 2, never an empty success.
pub(super) fn check_record_from_args(
    args: &[std::ffi::OsString],
) -> Result<serde_json::Value, String> {
    let dir = args
        .first()
        .ok_or_else(|| "--check-record needs <data dir>".to_owned())?;
    let path = std::path::Path::new(dir).join(summrise_bus::RECORD_FILE);
    if !path.exists() {
        return Err(format!("no record at {}", path.display()));
    }
    let bus = summrise_bus::Bus::open(std::path::Path::new(dir))
        .map_err(|error| format!("{}: {error}", path.display()))?;
    bus.check()
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let facts = bus
        .facts()
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let (oldest, newest) = bus
        .span()
        .map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(serde_json::json!({
        "ok": true,
        "record": facts,
        "oldest_ts_ms": oldest,
        "newest_ts_ms": newest,
    }))
}
