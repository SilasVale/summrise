//! The update audit: the closed-set lifecycle rows appended to `<data>/events.jsonl`, and the
//! operator override row that must be written before an override is applied.

use std::fs;
use std::io::{self, Write};
use std::path::Path;

use super::{is_sha256_hex, now_ms};
use crate::update::ReasonKind;

/// The closed set of structured update lifecycle events written to `events.jsonl`.
///
/// Three names, no free text: a check, an applied swap, and the one refusal event that covers both
/// `refused` and `rolled_back` outcomes. A reader never has to learn a fourth spelling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UpdateEventName {
    Check,
    Applied,
    Refused,
}

impl UpdateEventName {
    #[cfg(test)]
    pub(crate) const ALL: [Self; 3] = [Self::Check, Self::Applied, Self::Refused];

    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Check => "update.check",
            Self::Applied => "update.applied",
            Self::Refused => "update.refused",
        }
    }
}

/// The closed set of outcomes carried by an update event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UpdateEventOutcome {
    Checked,
    Applied,
    Refused,
    RolledBack,
}

impl UpdateEventOutcome {
    #[cfg(test)]
    pub(crate) const ALL: [Self; 4] = [
        Self::Checked,
        Self::Applied,
        Self::Refused,
        Self::RolledBack,
    ];

    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Checked => "checked",
            Self::Applied => "applied",
            Self::Refused => "refused",
            Self::RolledBack => "rolled_back",
        }
    }
}

/// One structured update lifecycle row, with every field present so readers never guess at a key.
pub(crate) struct UpdateEvent<'a> {
    pub(crate) name: UpdateEventName,
    pub(crate) ts_ms: u64,
    pub(crate) from: Option<&'a str>,
    pub(crate) to: Option<&'a str>,
    pub(crate) sha256: Option<&'a str>,
    pub(crate) outcome: UpdateEventOutcome,
    pub(crate) reason_kind: ReasonKind,
}

/// Append one update lifecycle row to `<data>/events.jsonl`, best effort.
///
/// The row is deliberately narrow: three closed-set strings, two version strings, one validated
/// digest, one observed timestamp and a null `run_id`. No reason text, token, environment value or
/// path can reach it. A failed write is loud but never stops the state change it describes.
pub(crate) fn append_update_event(data: &Path, event: &UpdateEvent<'_>) {
    let line = serde_json::json!({
        "event": event.name.as_str(),
        "ts_ms": event.ts_ms,
        "from": event.from,
        "to": event.to,
        "sha256": event.sha256.filter(|digest| is_sha256_hex(digest)),
        "outcome": event.outcome.as_str(),
        "reason_kind": event.reason_kind.as_str(),
        "run_id": Option::<&str>::None,
    });
    let mut text = line.to_string();
    text.push('\n');
    // B1 review #4: the old `create_dir_all(data)` was lost when this routed through
    // `event_log::append_line`. Restore it so an audit row written before the data directory exists
    // creates the directory instead of being dropped. Best effort, like the append itself: a disk
    // failure is loud but never stops the state change this row describes.
    if let Err(error) = std::fs::create_dir_all(data) {
        eprintln!(
            "summrise-device: cannot create the data directory for the update audit: {error}"
        );
        return;
    }
    // B1: the update audit and the forward audit share one process-wide append lock so two writers
    // cannot splice a torn line into the other's row. Rotation stays the audit's own (None).
    let write = crate::event_log::append_line(&data.join("events.jsonl"), &text, None);
    if let Err(error) = write {
        eprintln!("summrise-device: cannot record the update audit event: {error}");
    }
}

/// Append the operator's `force_reinstall` override to `<data>/events.jsonl`.
///
/// The event log is the device's append-only audit. An override is an exception to a policy
/// refusal, so it is recorded with the version, the digest and the rollback time that justified it.
/// Unlike the best-effort repair event, this returns its error: an override that cannot be audited
/// must not be applied.
pub(crate) fn record_force_reinstall(
    data: &Path,
    version: &str,
    sha256: &str,
    rolled_back_at_ms: u64,
) -> io::Result<()> {
    let line = serde_json::json!({
        "ts_ms": now_ms(),
        "event": "force_reinstall",
        "version": version,
        "sha256": sha256,
        "rolled_back_at_ms": rolled_back_at_ms,
    });
    let mut text = line.to_string();
    text.push('\n');
    fs::create_dir_all(data)?;
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(data.join("events.jsonl"))?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::super::tests::{saved, store_in, write_result_with_sha};
    use super::super::Store;
    use super::*;

    use summrise_core::UpdateCheckTrigger;

    use crate::test_support::TempDir;

    const UPDATE_EVENT_KEYS: [&str; 8] = [
        "event",
        "ts_ms",
        "from",
        "to",
        "sha256",
        "outcome",
        "reason_kind",
        "run_id",
    ];

    fn audit_rows(dir: &TempDir) -> Vec<serde_json::Value> {
        let path = dir.join("data").join("events.jsonl");
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Vec::new(),
            Err(error) => panic!("the event log is readable: {error}"),
        };
        text.lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str(line).expect("each event is one JSON object"))
            .collect()
    }

    fn write_result_with_reason(
        store: &Store,
        outcome: &str,
        version: Option<&str>,
        sha256: Option<&str>,
        reason: Option<&str>,
        reason_kind: Option<&str>,
        at_ms: u64,
    ) {
        let mut document = serde_json::json!({ "outcome": outcome, "at_ms": at_ms });
        if let Some(version) = version {
            document["version"] = serde_json::json!(version);
        }
        if let Some(sha256) = sha256 {
            document["sha256"] = serde_json::json!(sha256);
        }
        if let Some(reason) = reason {
            document["reason"] = serde_json::json!(reason);
        }
        if let Some(reason_kind) = reason_kind {
            document["reason_kind"] = serde_json::json!(reason_kind);
        }
        let path = store.swap_result_path();
        fs::create_dir_all(path.parent().expect("the result has a parent"))
            .expect("the install directory is creatable");
        fs::write(path, document.to_string()).expect("the supervisor's result is written");
    }

    #[test]
    fn update_audit_closed_sets_have_exactly_the_documented_spellings() {
        use crate::update::ReasonKind;

        let events: Vec<&str> = UpdateEventName::ALL
            .iter()
            .map(|name| name.as_str())
            .collect();
        assert_eq!(events, ["update.check", "update.applied", "update.refused"]);
        let outcomes: Vec<&str> = UpdateEventOutcome::ALL
            .iter()
            .map(|outcome| outcome.as_str())
            .collect();
        assert_eq!(outcomes, ["checked", "applied", "refused", "rolled_back"]);
        let reasons: Vec<&str> = ReasonKind::ALL.iter().map(|kind| kind.as_str()).collect();
        assert_eq!(
            reasons,
            [
                "none",
                "request",
                "signature",
                "digest",
                "version",
                "health",
                "policy",
                "rollback",
                "unspecified",
            ]
        );
    }

    #[test]
    fn update_audit_check_writes_one_complete_row_and_no_free_text() {
        let dir = TempDir::new("audit-check");
        let (store, _) = store_in(&dir);
        saved(&store);
        let from = store.load().expect("the document loads").install.version;

        store
            .record_update_check(1_700_000_000_123, UpdateCheckTrigger::Start)
            .expect("the check is recorded");

        let rows = audit_rows(&dir);
        assert_eq!(rows.len(), 1, "one check, one row");
        let row = &rows[0];
        let object = row.as_object().expect("an event is a JSON object");
        assert_eq!(object.len(), UPDATE_EVENT_KEYS.len());
        for key in UPDATE_EVENT_KEYS {
            assert!(object.contains_key(key), "every row carries `{key}`");
        }
        assert_eq!(row["event"], "update.check");
        assert_eq!(row["ts_ms"], 1_700_000_000_123u64);
        assert_eq!(row["from"], from);
        assert_eq!(row["outcome"], "checked");
        assert_eq!(row["reason_kind"], "none");
        assert!(row["run_id"].is_null(), "no call context is invented");
        let text = fs::read_to_string(dir.join("data").join("events.jsonl")).unwrap();
        assert!(
            !text.contains("start"),
            "the trigger is not copied as free text"
        );
    }

    #[test]
    fn update_audit_applied_emits_exactly_once() {
        let dir = TempDir::new("audit-applied");
        let (store, _) = store_in(&dir);
        saved(&store);
        let from = store.load().expect("the document loads").install.version;
        let sha = "ab".repeat(32);
        write_result_with_sha(&store, "applied", Some("2.0.4"), Some(&sha), 1_000);

        let mut state = store.load().expect("the document loads");
        assert!(store
            .apply_swap_result(&mut state)
            .expect("the result reads"));
        store.save(&state).expect("the document saves");

        let rows = audit_rows(&dir);
        assert_eq!(rows.len(), 1, "one applied result, one row");
        let row = &rows[0];
        assert_eq!(row["event"], "update.applied");
        assert_eq!(row["ts_ms"], 1_000u64);
        assert_eq!(row["from"], from);
        assert_eq!(row["to"], "2.0.4");
        assert_eq!(row["sha256"], sha);
        assert_eq!(row["outcome"], "applied");
        assert_eq!(row["reason_kind"], "none");
        assert!(row["run_id"].is_null());

        let mut again = store.load().expect("the document loads");
        assert!(!store
            .apply_swap_result(&mut again)
            .expect("the dedupe holds"));
        assert_eq!(
            audit_rows(&dir).len(),
            1,
            "a second reconcile emits nothing"
        );
    }

    #[test]
    fn update_audit_refusal_never_copies_its_free_text_reason() {
        let dir = TempDir::new("audit-refused");
        let (store, _) = store_in(&dir);
        saved(&store);
        let secret = "ghp_do_not_copy_this_token";
        write_result_with_reason(
            &store,
            "refused",
            None,
            None,
            Some(secret),
            Some("signature"),
            2_000,
        );

        let mut state = store.load().expect("the document loads");
        assert!(store
            .apply_swap_result(&mut state)
            .expect("the result reads"));
        store.save(&state).expect("the document saves");

        let rows = audit_rows(&dir);
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row["event"], "update.refused");
        assert_eq!(row["outcome"], "refused");
        assert_eq!(row["reason_kind"], "signature");
        assert!(row["sha256"].is_null());
        let text = fs::read_to_string(dir.join("data").join("events.jsonl")).unwrap();
        assert!(
            !text.contains(secret),
            "no secret or free text in the audit row"
        );
        assert!(
            store.load().unwrap().last_verdict.detail.contains(secret),
            "the free text stays in the operator-facing verdict"
        );
    }

    #[test]
    fn update_audit_legacy_rolled_back_result_is_honest_and_unspecified() {
        let dir = TempDir::new("audit-rollback");
        let (store, _) = store_in(&dir);
        saved(&store);
        write_result_with_sha(
            &store,
            "rolled_back",
            Some("2.0.5"),
            Some("not-a-digest"),
            3_000,
        );

        let mut state = store.load().expect("the document loads");
        assert!(store
            .apply_swap_result(&mut state)
            .expect("the result reads"));
        store.save(&state).expect("the document saves");

        let rows = audit_rows(&dir);
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(
            row["event"], "update.refused",
            "there is no fourth event type"
        );
        assert_eq!(row["outcome"], "rolled_back");
        assert_eq!(row["to"], "2.0.5");
        assert!(row["sha256"].is_null(), "a bad digest is not a digest");
        assert_eq!(
            row["reason_kind"], "unspecified",
            "legacy free text is not classified"
        );
    }

    #[test]
    fn update_audit_boot_claim_emits_once_and_short_circuit_emits_none() {
        let dir = TempDir::new("audit-boot");
        let (store, _) = store_in(&dir);
        let mut state = saved(&store);
        let previous = state.install.version.clone();
        state.install.version = "2.0.9".to_owned();

        assert!(store.record_version_change(&mut state, &previous, 4_000));
        let rows = audit_rows(&dir);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["event"], "update.applied");
        assert_eq!(rows[0]["ts_ms"], 4_000u64);
        assert_eq!(rows[0]["from"], previous);
        assert_eq!(rows[0]["to"], "2.0.9");
        assert_eq!(rows[0]["outcome"], "applied");
        assert_eq!(rows[0]["reason_kind"], "none");
        assert!(
            rows[0]["sha256"].is_null(),
            "a boot claim has no measured digest"
        );

        let mut state = store.load().expect("the document loads");
        assert!(!store.record_version_change(&mut state, "2.0.9", 5_000));
        assert_eq!(audit_rows(&dir).len(), 1, "an early return emits nothing");
    }

    #[test]
    fn update_audit_tail_filters_prefix_and_limit() {
        let dir = TempDir::new("audit-tail");
        let (store, _) = store_in(&dir);
        saved(&store);
        store
            .record_update_check(1_000, UpdateCheckTrigger::Start)
            .unwrap();
        store
            .record_update_check(2_000, UpdateCheckTrigger::Schedule)
            .unwrap();
        let path = dir.join("data").join("events.jsonl");
        let mut text = fs::read_to_string(&path).unwrap();
        text.push_str("not json at all\n");
        fs::write(&path, text).unwrap();

        let all = store.tail_events(10).expect("the generic tail still works");
        assert_eq!(all.len(), 3, "a non-JSON line survives as text");
        assert_eq!(
            all[2],
            serde_json::Value::String("not json at all".to_owned())
        );

        let updates = store
            .tail_update_events("update.", 1)
            .expect("the filtered tail reads");
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0]["ts_ms"], 2_000u64);
        let none = store
            .tail_update_events("repair.", 10)
            .expect("a foreign prefix reads");
        assert!(none.is_empty());
    }

    /// B1 review #4: routing the update audit through `event_log::append_line` lost the old
    /// `create_dir_all(data)`. A row written before the data directory exists must CREATE it rather
    /// than dropping the audit line with an `eprintln!`.
    #[test]
    fn update_audit_creates_a_missing_data_directory() {
        let dir = TempDir::new("audit-mkdir");
        let data = dir.join("not-yet-created").join("data");
        assert!(!data.exists(), "the fixture has no data directory yet");
        append_update_event(
            &data,
            &UpdateEvent {
                name: UpdateEventName::Applied,
                ts_ms: 1234,
                from: Some("1.0.0"),
                to: Some("1.0.1"),
                sha256: None,
                outcome: UpdateEventOutcome::Applied,
                reason_kind: ReasonKind::None,
            },
        );
        let text =
            fs::read_to_string(data.join("events.jsonl")).expect("the audit row was written");
        let row: serde_json::Value = serde_json::from_str(text.trim()).expect("one JSON row");
        assert_eq!(row["event"], "update.applied");
        assert_eq!(row["outcome"], "applied");
    }
}
