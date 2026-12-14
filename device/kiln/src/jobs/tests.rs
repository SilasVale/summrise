use std::fs;
use std::sync::atomic::Ordering;

use super::*;

/// A record that violates its state invariants is refused by
/// `write_record` with a typed error, in release builds as well as debug.
/// The rejected record is never written to disk.
#[test]
fn write_record_refuses_an_invariant_violation_without_persisting_it() {
    let root = std::env::temp_dir().join(format!(
        "kiln-write-record-invariant-{}-{}",
        std::process::id(),
        TEMPORARY_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let store = JobStore::open(&root).unwrap();
    let valid = store.create("req-invariant", "alpha", &[]).unwrap();
    assert_eq!(valid.state, JobState::Queued);

    // A queued job carrying a start time violates `valid_record`.
    let invalid = JobRecord {
        started_at: Some(now_ms()),
        ..valid.clone()
    };
    assert!(!valid_record(&invalid));
    assert_eq!(store.write_record(&invalid), Err(JobError::Corrupt));

    // The previously stored valid record is untouched by the refusal.
    assert_eq!(store.get(&valid.job_id).unwrap(), Some(valid));

    // An invalid record that is not already on disk is never persisted.
    let never_written = JobRecord {
        job_id: "j00000000000000000000000000000000".to_owned(),
        ..invalid
    };
    assert!(!valid_record(&never_written));
    assert_eq!(store.write_record(&never_written), Err(JobError::Corrupt));
    assert!(!store.record_path(&never_written.job_id).exists());
    let _ = fs::remove_dir_all(&root);
}
