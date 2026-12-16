//! The hidden `--check-record` mode: verify the record a running build keeps.
//!
//! `main` dispatches `--check-record <dir>` here; the verification itself — opening the
//! bus record, running SQLite's own integrity check, and reporting its facts as one JSON
//! line — is [`from_args`]'s whole job.

/// `--check-record <dir>`: verify the record a running build keeps, and print its facts.
///
/// The release milestone asks that a deployed build's record be verified, not assumed. This mode is
/// that check: the same `record.db` the bus wrote, opened by the same crate, checked with SQLite's
/// own integrity check and reported as one JSON line (path, size, schema, sequence bounds, moments).
/// A missing record is a failure with exit 2, never an empty success.
pub(crate) fn from_args(args: &[std::ffi::OsString]) -> Result<serde_json::Value, String> {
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

/// `main`'s `--check-record` arm: print the facts line on success, the refusal on stderr with
/// exit 2 (or 1 for an unexpected failure), exactly as the serving binary's one-shot dispatcher
/// has always answered.
pub(crate) fn run_from_args(args: &[std::ffi::OsString]) -> std::process::ExitCode {
    match from_args(args) {
        Ok(facts) => {
            println!("{facts}");
            std::process::ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("summrise-device: {error}");
            std::process::ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn check_record_reports_a_record_and_refuses_a_missing_one() {
        let dir = crate::test_support::TempDir::new("check-record-mode");
        {
            let path: &std::path::Path = dir.as_ref();
            let bus = summrise_bus::Bus::open(path).expect("the record opens");
            bus.publish("boot", serde_json::json!({}))
                .expect("a row writes");
        }
        let facts =
            super::from_args(&[dir.as_ref().as_os_str().to_owned()]).expect("the record checks");
        assert_eq!(facts["ok"], true);
        assert_eq!(facts["record"]["last_seq"], 1);
        assert_eq!(facts["record"]["schema_version"], 1);
        assert!(
            facts["record"]["path"]
                .as_str()
                .is_some_and(|path| path.ends_with("record.db")),
            "{facts}"
        );
        assert!(facts["oldest_ts_ms"].as_i64().is_some(), "{facts}");

        let missing = crate::test_support::TempDir::new("check-record-missing");
        assert!(
            super::from_args(&[missing.as_ref().as_os_str().to_owned()]).is_err(),
            "a missing record is a failure, not an empty success"
        );
    }
}
