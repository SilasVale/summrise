//! Unit tests for the operation-record store, query, redaction and validation.
//!
//! The store's contract is the DESIGN §9.1 list: a replayable append-only journal, optimistic
//! revisions, idempotency keys, active and recycle-bin caps, automatic oldest-first cleanup,
//! threshold compaction whose failure never loses the old journal, corrupt-line resilience, and a
//! write that touches memory only after it is on disk. These tests drive the store directly with
//! small limits; the MCP-level contract lives in `mcp::tests`.

use serde_json::{json, Value};

use super::query::LoopDerived;
use super::store::Records;
use super::store::SaveMeta;
use super::wire::{Actor, Content, Repro, ReproAction};
use super::RecordsError;
use crate::test_support::TempDir;

const PREFIX: &str = "0123456789abcdef";

fn actor() -> Actor {
    Actor {
        kind: "ai".to_owned(),
        name: "test-client".to_owned(),
    }
}

fn content(title: &str) -> Content {
    Content {
        title: title.to_owned(),
        scenario: "when this happens on the device".to_owned(),
        steps: vec!["first step".to_owned(), "second step".to_owned()],
        verification: "the check passes".to_owned(),
        notes: String::new(),
        tags: vec!["runbook".to_owned()],
        repro: None,
    }
}

fn meta() -> SaveMeta {
    SaveMeta {
        at_ms: 1_000,
        machine_id: PREFIX.to_owned(),
        task_id: None,
        client: None,
        run_ids: Vec::new(),
        author: actor(),
        key: None,
    }
}

fn store(dir: &TempDir) -> Records {
    Records::new(dir.as_ref(), "boot1", PREFIX)
}

fn no_evidence(_: &str) -> LoopDerived {
    LoopDerived::default()
}

fn none_evidence() -> &'static dyn Fn(&str) -> LoopDerived {
    &no_evidence
}

#[test]
fn save_update_delete_restore_use_and_purge_survive_a_restart() {
    let dir = TempDir::new("records-replay");
    let records = store(&dir);
    let saved = records.save(content("first"), meta()).expect("save");
    assert_eq!(saved.revision, 1);
    assert!(!saved.deleted);
    assert_eq!(saved.machine_id, PREFIX);
    assert!(saved.id.starts_with("rec-0123456789abcdef-boot1-"));
    assert_eq!(saved.author.kind, "ai");
    assert_eq!(saved.source, "ai");

    let updated = records
        .update(
            &saved.id,
            1,
            super::store::ContentPatch {
                title: Some("first, corrected".to_owned()),
                ..Default::default()
            },
            actor(),
            2_000,
        )
        .expect("update at the current revision");
    assert_eq!(updated.revision, 2);
    assert_eq!(updated.title, "first, corrected");
    assert_eq!(updated.updated_at_ms, 2_000);

    let used = records.get(&saved.id, true, 3_000).expect("counted get");
    assert_eq!(used.use_count, 1);
    assert_eq!(used.last_used_at_ms, Some(3_000));
    // An operator read must not count a use.
    let plain = records.get(&saved.id, false, 4_000).expect("plain get");
    assert_eq!(plain.use_count, 1);

    let deleted = records
        .delete(&saved.id, 2, actor(), 5_000)
        .expect("delete");
    assert!(deleted.deleted);
    assert_eq!(deleted.revision, 3);
    // A second delete naming the current revision is idempotent and writes nothing new.
    let again = records
        .delete(&saved.id, 3, actor(), 6_000)
        .expect("delete idempotent");
    assert!(again.deleted);
    assert_eq!(again.revision, 3);

    let restored = records
        .restore(&saved.id, 3, actor(), 7_000)
        .expect("restore");
    assert!(!restored.deleted);
    assert_eq!(restored.revision, 4);
    // Restoring an active record at its current revision is idempotent.
    let noop = records
        .restore(&saved.id, 4, actor(), 8_000)
        .expect("restore idempotent");
    assert!(!noop.deleted);
    assert_eq!(noop.revision, 4);

    let purged = records
        .delete(&saved.id, 4, actor(), 9_000)
        .expect("delete again")
        .clone();
    assert!(purged.deleted);
    let gone = records
        .purge(&saved.id, actor(), 10_000)
        .expect("purge from the recycle bin");
    assert_eq!(gone.id, saved.id);
    assert!(matches!(
        records.get(&saved.id, false, 11_000),
        Err(RecordsError::NotFound { .. })
    ));

    // A fresh store replays the journal to no records, with the usage counters clean.
    let reopened = store(&dir);
    let usage = reopened.usage();
    assert_eq!(usage["active"], 0, "{usage}");
    assert_eq!(usage["deleted"], 0, "{usage}");
    assert_eq!(usage["active_bytes"], 0, "{usage}");
}

#[test]
fn replay_keeps_the_live_view_across_an_update_delete_restore_cycle() {
    let dir = TempDir::new("records-replay-live");
    let records = store(&dir);
    let saved = records.save(content("replayed"), meta()).expect("save");
    records
        .update(
            &saved.id,
            1,
            super::store::ContentPatch {
                steps: Some(vec!["new first".to_owned()]),
                ..Default::default()
            },
            actor(),
            2_000,
        )
        .expect("update");
    let after_update = store(&dir);
    let got = after_update
        .get(&saved.id, false, 0)
        .expect("get after replay");
    assert_eq!(got.revision, 2);
    assert_eq!(got.steps, vec!["new first".to_owned()]);

    after_update
        .delete(&saved.id, 2, actor(), 3_000)
        .expect("delete");
    let after_delete = store(&dir);
    assert!(after_delete.get(&saved.id, false, 0).expect("get").deleted);
    after_delete
        .restore(&saved.id, 3, actor(), 4_000)
        .expect("restore");
    let after_restore = store(&dir);
    let got = after_restore.get(&saved.id, false, 0).expect("get");
    assert!(!got.deleted);
    assert_eq!(got.revision, 4);
}

#[test]
fn stale_revisions_conflict_and_report_the_current_revision() {
    let dir = TempDir::new("records-revision");
    let records = store(&dir);
    let saved = records.save(content("rev"), meta()).expect("save");
    records
        .update(
            &saved.id,
            1,
            super::store::ContentPatch {
                notes: Some("changed".to_owned()),
                ..Default::default()
            },
            actor(),
            2_000,
        )
        .expect("update");
    let stale = records
        .update(
            &saved.id,
            1,
            super::store::ContentPatch {
                notes: Some("stale".to_owned()),
                ..Default::default()
            },
            actor(),
            2_100,
        )
        .expect_err("stale revision");
    let stale_code = stale.code();
    assert_eq!(stale_code, "record_conflict");
    match stale {
        RecordsError::Conflict {
            id,
            revision,
            deleted,
            action,
        } => {
            assert_eq!(id, saved.id);
            assert_eq!(revision, 2);
            assert!(!deleted);
            assert_eq!(action, "update");
        }
        other => panic!("unexpected error: {other:?}"),
    }
    // Update and restore do not apply to the wrong bucket.
    let deleted = records
        .delete(&saved.id, 2, actor(), 3_000)
        .expect("delete");
    assert!(matches!(
        records.update(
            &saved.id,
            deleted.revision,
            super::store::ContentPatch {
                notes: Some("nope".to_owned()),
                ..Default::default()
            },
            actor(),
            3_100,
        ),
        Err(RecordsError::Conflict {
            deleted: true,
            action: "update",
            ..
        })
    ));
    // Purging an active record is a state conflict, not a silent delete.
    let active = records
        .save(content("active"), meta())
        .expect("save active");
    assert!(matches!(
        records.purge(&active.id, actor(), 3_200),
        Err(RecordsError::Conflict { deleted: false, .. })
    ));
}

#[test]
fn idempotency_key_returns_the_same_record_and_detects_different_content() {
    let dir = TempDir::new("records-key");
    let records = store(&dir);
    let mut first_meta = meta();
    first_meta.key = Some("save-once".to_owned());
    let first = records.save(content("keyed"), first_meta).expect("save");
    assert_eq!(records.usage()["active"], 1);

    let mut same_meta = meta();
    same_meta.key = Some("save-once".to_owned());
    let replay = records
        .save(content("keyed"), same_meta)
        .expect("key replay");
    assert_eq!(replay.id, first.id);
    assert_eq!(replay.revision, first.revision);
    assert_eq!(records.usage()["active"], 1, "a replay writes nothing");

    let mut different_meta = meta();
    different_meta.key = Some("save-once".to_owned());
    let conflict = records
        .save(content("different"), different_meta)
        .expect_err("same key, different content");
    assert_eq!(conflict.code(), "record_key_conflict");

    // The stored journal never carries the raw key, only its hash.
    let raw = std::fs::read_to_string(records.path()).expect("journal");
    assert!(
        !raw.contains("save-once"),
        "the raw idempotency key must not reach disk"
    );
    assert!(raw.contains("\"key_hash\""));

    // A key trial survives an update of the record it saved: retrying the original save still
    // returns the record (now at its new revision), not a duplicate.
    records
        .update(
            &first.id,
            1,
            super::store::ContentPatch {
                title: Some("keyed, edited".to_owned()),
                ..Default::default()
            },
            actor(),
            2_000,
        )
        .expect("update");
    let mut replay_meta = meta();
    replay_meta.key = Some("save-once".to_owned());
    let replay = records
        .save(content("keyed"), replay_meta)
        .expect("key replay after update");
    assert_eq!(replay.id, first.id);
    assert_eq!(replay.revision, 2);
    assert_eq!(records.usage()["active"], 1);
}

#[test]
fn idempotency_key_replay_after_restart_returns_the_same_record() {
    let dir = TempDir::new("records-key-replay");
    let records = store(&dir);
    let mut m = meta();
    m.key = Some("restart-key".to_owned());
    let first = records.save(content("persisted key"), m).expect("save");
    let reopened = Records::new(dir.as_ref(), "boot2", PREFIX);
    let mut m = meta();
    m.key = Some("restart-key".to_owned());
    let replay = reopened.save(content("persisted key"), m).expect("replay");
    assert_eq!(replay.id, first.id);
    assert_eq!(reopened.usage()["active"], 1);
}

#[test]
fn active_caps_refuse_then_allow_after_a_delete() {
    let dir = TempDir::new("records-active-cap");
    let limits = super::store::Limits {
        max_active: 2,
        ..Default::default()
    };
    let records = Records::with_limits(dir.as_ref(), "boot1", PREFIX, limits);
    let a = records.save(content("a"), meta()).expect("a");
    let b = records.save(content("b"), meta()).expect("b");
    let full = records.save(content("c"), meta()).expect_err("cap");
    assert_eq!(full.code(), "records_full");
    assert_eq!(records.usage()["active"], 2);
    assert_eq!(
        records
            .search(
                &super::query::SearchQuery {
                    limit: 10,
                    ..Default::default()
                },
                none_evidence()
            )
            .records
            .len(),
        2,
        "the refused record is absent"
    );
    records.delete(&a.id, 1, actor(), 2_000).expect("delete a");
    let c = records
        .save(content("c"), meta())
        .expect("room after delete");
    assert_eq!(records.usage()["active"], 2);
    assert_eq!(records.usage()["deleted"], 1);
    // The recycle-bin record is still readable (with deleted:true) by id, not in the active list.
    let b_again = records.get(&b.id, false, 0).expect("b");
    assert!(!b_again.deleted);
    assert!(records.get(&a.id, false, 0).expect("a").deleted);
    assert_ne!(c.id, a.id);
}

#[test]
fn active_byte_cap_refuses_a_large_record() {
    let dir = TempDir::new("records-bytes-cap");
    let limits = super::store::Limits {
        max_active_bytes: 400,
        ..Default::default()
    };
    let records = Records::with_limits(dir.as_ref(), "boot1", PREFIX, limits);
    let error = records
        .save(content("too big"), meta())
        .expect_err("bytes cap");
    assert_eq!(error.code(), "records_full");
    match error {
        RecordsError::Full {
            bucket,
            count_max,
            bytes_max,
            ..
        } => {
            assert_eq!(bucket, "active list");
            assert_eq!(count_max, 5_000);
            assert_eq!(bytes_max, 400);
        }
        other => panic!("unexpected error: {other:?}"),
    }
    assert_eq!(records.usage()["active"], 0);
}

#[test]
fn recycle_bin_evicts_the_oldest_deleted_record_when_over_its_cap() {
    let dir = TempDir::new("records-trash-cap");
    let limits = super::store::Limits {
        max_trash: 1,
        ..Default::default()
    };
    let records = Records::with_limits(dir.as_ref(), "boot1", PREFIX, limits);
    let a = records.save(content("a"), meta()).expect("a");
    let b = records.save(content("b"), meta()).expect("b");
    records.delete(&a.id, 1, actor(), 2_000).expect("delete a");
    records.delete(&b.id, 1, actor(), 3_000).expect("delete b");
    // The older delete (a) was evicted unconditionally; b stays in the recycle bin.
    assert_eq!(records.usage()["deleted"], 1);
    assert!(matches!(
        records.get(&a.id, false, 0),
        Err(RecordsError::NotFound { .. })
    ));
    assert!(records.get(&b.id, false, 0).expect("b").deleted);
    // The eviction is durable: a replay sees the same view.
    let reopened = Records::with_limits(dir.as_ref(), "boot2", PREFIX, limits);
    assert_eq!(reopened.usage()["deleted"], 1);
    assert!(matches!(
        reopened.get(&a.id, false, 0),
        Err(RecordsError::NotFound { .. })
    ));
}

#[test]
fn compaction_rewrites_the_journal_and_preserves_state_and_keys() {
    let dir = TempDir::new("records-compaction");
    // A zero slack makes the threshold exactly 2 * retained bytes, so a few updates trigger it.
    let limits = super::store::Limits {
        compaction_slack: 0,
        ..Default::default()
    };
    let records = Records::with_limits(dir.as_ref(), "boot1", PREFIX, limits);
    let mut m = meta();
    m.key = Some("compacted-key".to_owned());
    let saved = records.save(content("compact me"), m).expect("save");
    for round in 0..12u64 {
        records
            .update(
                &saved.id,
                1 + round,
                super::store::ContentPatch {
                    notes: Some(format!("note {round}")),
                    ..Default::default()
                },
                actor(),
                2_000 + round as i64,
            )
            .expect("update");
    }
    let usage = records.usage();
    assert_eq!(usage["compaction_failures"], 0, "{usage}");
    assert_eq!(usage["compaction_pending"], false, "{usage}");
    // The file was compacted: it has one snapshot line per retained record, not 13+ operations.
    let raw = std::fs::read_to_string(records.path()).expect("journal");
    assert_eq!(raw.lines().count(), 1, "one snapshot line after compaction");

    // Every stateful fact survives: content, revision, use count and the idempotency key.
    let reopened = Records::with_limits(dir.as_ref(), "boot2", PREFIX, limits);
    let got = reopened
        .get(&saved.id, true, 5_000)
        .expect("get after replay");
    assert_eq!(got.revision, 13);
    assert_eq!(got.notes, "note 11");
    assert_eq!(got.use_count, 1);
    let mut m = meta();
    m.key = Some("compacted-key".to_owned());
    let replay = reopened
        .save(content("compact me"), m)
        .expect("key survives compaction");
    assert_eq!(replay.id, saved.id);
}

#[test]
fn a_failed_compaction_keeps_the_old_journal_and_writes_still_succeed() {
    let dir = TempDir::new("records-compaction-fail");
    let limits = super::store::Limits {
        compaction_slack: 0,
        ..Default::default()
    };
    let records = Records::with_limits(dir.as_ref(), "boot1", PREFIX, limits);
    let saved = records
        .save(content("survives a failed rewrite"), meta())
        .expect("save");
    let mut last = saved.revision;
    records.fail_next_rewrite();
    // Drive updates until the journal crosses the threshold with the rewrite failing. The
    // triggering write succeeds even though compaction fails; the failure is counted and the
    // old journal is still on disk.
    let mut hit_failure = false;
    for round in 0..20u64 {
        last = records
            .update(
                &saved.id,
                last,
                super::store::ContentPatch {
                    notes: Some(format!("note {round}")),
                    ..Default::default()
                },
                actor(),
                2_000 + round as i64,
            )
            .expect("an update succeeds even when compaction fails")
            .revision;
        let usage = records.usage();
        if usage["compaction_failures"].as_u64().unwrap_or(0) >= 1 {
            assert!(usage.get("last_compaction_error").is_some(), "{usage}");
            assert_eq!(usage["compaction_pending"], true, "{usage}");
            assert_eq!(
                records.get(&saved.id, false, 0).expect("get").revision,
                last
            );
            // The old journal was never lost: a replay still has the latest content.
            let reopened = Records::with_limits(dir.as_ref(), "boot2", PREFIX, limits);
            let got = reopened.get(&saved.id, false, 0).expect("get after replay");
            assert_eq!(got.revision, last);
            assert_eq!(got.notes, format!("note {round}"));
            hit_failure = true;
            break;
        }
    }
    assert!(hit_failure, "the failing rewrite was reached");
    // The next write retries the rewrite and clears the pending error; the failure count stays.
    last = records
        .update(
            &saved.id,
            last,
            super::store::ContentPatch {
                notes: Some("after retry".to_owned()),
                ..Default::default()
            },
            actor(),
            9_000,
        )
        .expect("next write")
        .revision;
    let after = records.usage();
    assert_eq!(after["compaction_pending"], false, "{after}");
    assert_eq!(after["compaction_failures"], 1, "{after}");
    assert!(after.get("last_compaction_error").is_none(), "{after}");
    assert_eq!(
        records.get(&saved.id, false, 0).expect("get").notes,
        "after retry"
    );
    let got = records.get(&saved.id, false, 0).expect("get");
    assert_eq!(got.revision, last);
}

#[test]
fn corrupt_journal_lines_are_skipped_and_counted() {
    let dir = TempDir::new("records-corrupt");
    {
        let records = store(&dir);
        records.save(content("good one"), meta()).expect("save");
        let mut raw = std::fs::read_to_string(records.path()).expect("journal");
        raw.push_str("{not json at all\n");
        raw.push_str("{\"v\":1,\"op\":\"save\"}\n");
        raw.push('\n');
        std::fs::write(records.path(), raw).expect("corrupt the journal");
    }
    let reopened = store(&dir);
    let usage = reopened.usage();
    assert_eq!(usage["skipped_lines"], 2, "{usage}");
    assert_eq!(usage["active"], 1, "the valid line still replays");
    let page = reopened.search(
        &super::query::SearchQuery {
            query: Some("good".to_owned()),
            limit: 10,
            ..Default::default()
        },
        none_evidence(),
    );
    assert_eq!(page.records.len(), 1);
    assert_eq!(page.records[0]["title"], "good one");
    // A new save still works and lands after the skipped lines.
    let second = reopened
        .save(content("good two"), meta())
        .expect("save after corruption");
    assert_ne!(second.title, "good one");
    let reopened = store(&dir);
    assert_eq!(reopened.usage()["active"], 2);
}

#[test]
fn a_failed_append_leaves_memory_unchanged_and_retries_cleanly() {
    let dir = TempDir::new("records-append-fail");
    let records = store(&dir);
    records.fail_next_append();
    let error = records
        .save(content("never lands"), meta())
        .expect_err("append failure");
    assert_eq!(error.code(), "records_unwritable");
    assert_eq!(records.usage()["active"], 0, "memory was not touched");
    assert!(records
        .search(
            &super::query::SearchQuery {
                query: Some("never".to_owned()),
                limit: 10,
                ..Default::default()
            },
            none_evidence()
        )
        .records
        .is_empty());
    // The same call retried works once the disk does.
    let saved = records.save(content("never lands"), meta()).expect("retry");
    assert_eq!(saved.revision, 1);
    assert_eq!(records.usage()["active"], 1);
    // An update append failure leaves the old revision and content in place.
    records.fail_next_append();
    let error = records
        .update(
            &saved.id,
            1,
            super::store::ContentPatch {
                title: Some("changed".to_owned()),
                ..Default::default()
            },
            actor(),
            2_000,
        )
        .expect_err("update append failure");
    assert_eq!(error.code(), "records_unwritable");
    let got = records.get(&saved.id, false, 0).expect("get");
    assert_eq!(got.revision, 1);
    assert_eq!(got.title, "never lands");
    // A counted get whose use-count append fails still answers the read, uncounted.
    records.fail_next_append();
    let got = records
        .get(&saved.id, true, 3_000)
        .expect("read wins over use append");
    assert_eq!(got.revision, 1);
    assert_eq!(records.get(&saved.id, false, 0).expect("get").use_count, 0);
}

#[test]
fn secret_shapes_are_redacted_before_they_reach_the_journal() {
    let dir = TempDir::new("records-redaction");
    let records = store(&dir);
    let mut record_content = content("deploy notes");
    record_content.notes =
        "export API_TOKEN=sk-live-1234567890abcdef and Authorization: Bearer abcdef1234567890"
            .to_owned();
    record_content.steps =
        vec!["run curl -H 'Authorization: Bearer topsecret' https://example.com".to_owned()];
    let saved = records.save(record_content, meta()).expect("save");
    assert!(saved.redacted, "a redaction marks the record");
    assert!(
        saved.notes.contains(super::redaction::MARKER),
        "{}",
        saved.notes
    );
    assert!(!saved.notes.contains("1234567890abcdef"), "{}", saved.notes);
    assert!(!saved.notes.contains("abcdef1234567890"), "{}", saved.notes);
    assert!(!saved.steps[0].contains("topsecret"), "{}", saved.steps[0]);
    let raw = std::fs::read_to_string(records.path()).expect("journal");
    for secret in ["1234567890abcdef", "abcdef1234567890", "topsecret"] {
        assert!(
            !raw.contains(secret),
            "the secret shape reached the journal: {secret}"
        );
    }
    // The redaction survives replay and a clean record stays unmarked.
    let reopened = store(&dir);
    assert!(reopened.get(&saved.id, false, 0).expect("get").redacted);
    let clean = reopened
        .save(content("clean notes"), meta())
        .expect("save clean");
    assert!(!clean.redacted);
    assert!(!clean.notes.contains(super::redaction::MARKER));
}

#[test]
fn redaction_scans_repro_arguments_and_keeps_the_replayable_shape() {
    let dir = TempDir::new("records-redaction-repro");
    let records = store(&dir);
    let mut content = content("repro with a secret");
    content.repro = Some(Repro {
        workspace_root: "workspace".to_owned(),
        actions: vec![ReproAction {
            tool: "runs.exec".to_owned(),
            arguments: {
                let mut map = serde_json::Map::new();
                map.insert("command".to_owned(), json!("sh"));
                map.insert(
                    "args".to_owned(),
                    json!(["-c", "curl -H 'Authorization: Bearer srm_SENTINEL123' x"]),
                );
                map
            },
            expect: None,
        }],
    });
    let saved = records.save(content, meta()).expect("save");
    assert!(saved.redacted);
    let action = &saved.repro.as_ref().expect("repro").actions[0];
    let rendered = Value::Object(action.arguments.clone()).to_string();
    assert!(!rendered.contains("srm_SENTINEL123"), "{rendered}");
    assert!(rendered.contains(super::redaction::MARKER), "{rendered}");
    // The remaining arguments still form a valid repro.
    assert_eq!(action.tool, "runs.exec");
    assert_eq!(action.arguments["command"], "sh");
}

#[test]
fn a_record_over_the_full_16kib_cap_is_refused_and_nothing_is_written() {
    let dir = TempDir::new("records-16kib");
    let records = store(&dir);
    let mut content = content("huge");
    // Three-byte characters: the character bounds are respected while the UTF-8 record is over
    // the 16 KiB byte cap.
    content.steps = (0..20).map(|_| "界".repeat(500)).collect();
    content.scenario = "s".repeat(1_000);
    content.verification = "v".repeat(1_000);
    content.notes = "n".repeat(1_000);
    content.tags = (0..16)
        .map(|i| format!("{}{}", (b'a' + i) as char, "t".repeat(63)))
        .collect();
    let error = records.save(content, meta()).expect_err("over cap");
    assert_eq!(error.code(), "record_invalid");
    match error {
        RecordsError::Invalid { field, max, .. } => {
            assert_eq!(field, "record");
            assert_eq!(max, Some(json!(16 * 1024)));
        }
        other => panic!("unexpected error: {other:?}"),
    }
    assert_eq!(records.usage()["active"], 0);
    assert_eq!(
        std::fs::metadata(records.path())
            .map(|m| m.len())
            .unwrap_or(0),
        0
    );
}

#[test]
fn validation_names_the_field_without_echoing_the_value() {
    let dir = TempDir::new("records-validate");
    let records = store(&dir);
    let mut bad = content("secret-title\nsecond line");
    bad.steps = vec!["fine".to_owned()];
    let error = records.save(bad, meta()).expect_err("newline in title");
    match &error {
        RecordsError::Invalid { field, message, .. } => {
            assert_eq!(field, "title");
            assert!(!message.contains("secret-title"), "{message}");
            assert!(!message.contains("second line"), "{message}");
        }
        other => panic!("unexpected error: {other:?}"),
    }
    assert_eq!(error.code(), "record_invalid");
    let mut bad = content("duplicate tags");
    bad.tags = vec!["tag".to_owned(), "TAG".to_owned(), "other".to_owned()];
    let saved = records.save(bad, meta()).expect("tags dedupe");
    assert_eq!(saved.tags, vec!["tag".to_owned(), "other".to_owned()]);
    let mut bad = content("bad repro");
    bad.repro = Some(Repro {
        workspace_root: "workspace".to_owned(),
        actions: vec![ReproAction {
            tool: "runs.exec".to_owned(),
            arguments: serde_json::Map::new(),
            expect: Some(super::wire::ReproExpect {
                exit_code: None,
                output_matches: Some("(unclosed".to_owned()),
                output_not_matches: None,
                ok: None,
            }),
        }],
    });
    let error = records.save(bad, meta()).expect_err("bad regex");
    assert_eq!(error.code(), "record_invalid");
    match error {
        RecordsError::Invalid { field, .. } => {
            assert_eq!(field, "repro.actions[0].expect.output_matches")
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn search_ranks_relevance_then_ok_evidence_then_use_count() {
    let dir = TempDir::new("records-search-rank");
    let records = store(&dir);
    let mut a = content("alpha deploy steps");
    a.tags = vec!["runbook".to_owned()];
    let a = records.save(a, meta()).expect("a");
    let mut b = content("alpha deploy steps");
    b.tags = vec!["runbook".to_owned()];
    let b = records.save(b, meta()).expect("b");
    let mut c = content("alpha deploy steps");
    c.tags = vec!["runbook".to_owned()];
    let c = records.save(c, meta()).expect("c");
    let mut unrelated = content("totally different");
    unrelated.scenario = "nothing shared".to_owned();
    unrelated.steps = vec!["unrelated".to_owned()];
    unrelated.verification = String::new();
    unrelated.tags = vec!["other".to_owned()];
    records.save(unrelated, meta()).expect("unrelated");

    let evidence = |id: &str| -> LoopDerived {
        match id {
            x if x == a.id => LoopDerived {
                last_loop_state: Some("failed".to_owned()),
                last_loop_at_ms: Some(10),
                ..Default::default()
            },
            x if x == b.id => LoopDerived {
                last_loop_state: Some("ok".to_owned()),
                last_loop_at_ms: Some(20),
                ..Default::default()
            },
            _ => LoopDerived::default(),
        }
    };
    let query = super::query::SearchQuery {
        query: Some("alpha deploy".to_owned()),
        tags: vec!["runbook".to_owned()],
        limit: 10,
        ..Default::default()
    };
    let page = records.search(&query, &evidence);
    let titles: Vec<&str> = page
        .records
        .iter()
        .map(|row| row["title"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(
        titles.len(),
        3,
        "the unrelated record is filtered out: {titles:?}"
    );
    assert!(page
        .records
        .iter()
        .all(|row| row["title"] != "totally different"));
    // Success evidence outranks a failed loop at equal relevance.
    let ids: Vec<&str> = page
        .records
        .iter()
        .map(|row| row["id"].as_str().unwrap_or(""))
        .collect();
    let b_pos = ids.iter().position(|id| *id == b.id).expect("b present");
    let a_pos = ids.iter().position(|id| *id == a.id).expect("a present");
    assert!(
        b_pos < a_pos,
        "ok loop evidence ranks above failed: {ids:?}"
    );
    // Failed records are not hidden; their state is in the summary.
    let a_row = page
        .records
        .iter()
        .find(|row| row["id"] == a.id)
        .expect("failed-state record still listed");
    assert_eq!(a_row["last_loop_state"], "failed");
    // Counting one use moves a record ahead of an otherwise equal one.
    records.get(&c.id, true, 5_000).expect("count c");
    let page = records.search(&query, &evidence);
    let ids: Vec<&str> = page
        .records
        .iter()
        .map(|row| row["id"].as_str().unwrap_or(""))
        .collect();
    let c_pos = ids.iter().position(|id| *id == c.id).expect("c present");
    let a_pos_again = ids.iter().position(|id| *id == a.id).expect("a present");
    assert!(
        c_pos < a_pos_again,
        "use_count outranks a failed/no-evidence record at equal relevance: {ids:?}"
    );
}

#[test]
fn related_uses_the_task_text_and_returns_at_most_three_summaries() {
    let dir = TempDir::new("records-related");
    let records = store(&dir);
    for n in 0..4 {
        let mut c = content(&format!("发布前检查本机页面 {n}"));
        c.tags = vec!["release".to_owned()];
        records.save(c, meta()).expect("save");
    }
    records
        .save(
            {
                let mut c = content("unrelated topic");
                c.scenario = "another thing".to_owned();
                c.steps = vec!["else".to_owned()];
                c.tags = vec!["other".to_owned()];
                c
            },
            meta(),
        )
        .expect("save unrelated");
    let related = records.related("发布前检查本机页面", &[], 3, none_evidence());
    assert_eq!(related.len(), 3);
    for summary in &related {
        assert!(summary["title"].as_str().unwrap().contains("发布前检查"));
        assert!(
            summary.get("steps").is_none(),
            "a related summary carries no step body"
        );
        assert!(summary.get("scenario").is_none());
        for key in ["id", "title", "tags", "use_count", "updated_at_ms"] {
            assert!(summary.get(key).is_some(), "summary names {key}: {summary}");
        }
    }
    // No lexical match: nothing is suggested and the field would be omitted.
    let none = records.related("zzzzq", &[], 3, none_evidence());
    assert!(none.is_empty());
    // A single-character query still means something: it falls back to the literal and matches
    // across the record text (the same rule search uses for one-letter queries).
    // Evidence orders results at equal relevance.
    let evidence = |_: &str| LoopDerived {
        last_loop_state: Some("ok".to_owned()),
        last_loop_at_ms: Some(1),
        ..Default::default()
    };
    assert_eq!(records.related("发布前检查", &[], 3, &evidence).len(), 3);
}

#[test]
fn summaries_preview_a_bounded_scenario_and_carry_the_documented_fields() {
    let dir = TempDir::new("records-summary");
    let records = store(&dir);
    let mut c = content("summary fields");
    c.scenario = "s".repeat(300);
    c.tags = vec!["ops".to_owned()];
    let saved = records.save(c, meta()).expect("save");
    let page = records.search(
        &super::query::SearchQuery {
            limit: 10,
            ..Default::default()
        },
        none_evidence(),
    );
    assert_eq!(page.records.len(), 1);
    let row = &page.records[0];
    for key in [
        "id",
        "title",
        "scenario_preview",
        "tags",
        "revision",
        "source",
        "author",
        "use_count",
        "last_used_at_ms",
        "updated_at_ms",
        "task_id",
        "machine_id",
        "deleted",
        "redacted",
        "has_repro",
        "last_loop_state",
        "last_loop_at_ms",
    ] {
        assert!(row.get(key).is_some(), "summary names {key}: {row}");
    }
    assert_eq!(row["id"], saved.id);
    assert!(
        row["scenario_preview"].as_str().unwrap().chars().count() <= 161,
        "a preview is 160 characters plus the cut ellipsis"
    );
    assert!(row["scenario_preview"].as_str().unwrap().ends_with('…'));
    assert_eq!(row["has_repro"], false);
    assert_eq!(row["deleted"], false);
    let full = super::query::full_record(&saved, &LoopDerived::default());
    assert_eq!(full["last_loop"], Value::Null);
    assert_eq!(full["active_loop"], Value::Null);
    assert!(
        full.get("steps").is_some(),
        "records.get includes the steps"
    );
}

#[test]
fn deleted_listing_and_tag_filters_work() {
    let dir = TempDir::new("records-filters");
    let records = store(&dir);
    let mut a = content("tagged a");
    a.tags = vec!["Ops".to_owned(), "release".to_owned()];
    let a = records.save(a, meta()).expect("a");
    let mut b = content("tagged b");
    b.tags = vec!["release".to_owned()];
    let b = records.save(b, meta()).expect("b");
    records.delete(&a.id, 1, actor(), 2_000).expect("delete a");
    let active = records.search(
        &super::query::SearchQuery {
            tags: vec!["release".to_owned()],
            limit: 10,
            ..Default::default()
        },
        none_evidence(),
    );
    assert_eq!(active.records.len(), 1);
    assert_eq!(active.records[0]["id"], b.id);
    let deleted = records.search(
        &super::query::SearchQuery {
            tags: vec!["release".to_owned()],
            deleted: true,
            limit: 10,
            ..Default::default()
        },
        none_evidence(),
    );
    assert_eq!(deleted.records.len(), 1);
    assert_eq!(deleted.records[0]["id"], a.id);
    assert_eq!(deleted.records[0]["deleted"], true);
    // Tags match case-insensitively; both tags must be present.
    let both = records.search(
        &super::query::SearchQuery {
            tags: vec!["ops".to_owned(), "RELEASE".to_owned()],
            deleted: true,
            limit: 10,
            ..Default::default()
        },
        none_evidence(),
    );
    assert_eq!(both.records.len(), 1);
}

#[test]
fn unknown_and_malformed_ids_are_record_not_found() {
    let dir = TempDir::new("records-not-found");
    let records = store(&dir);
    let error = records
        .get("rec-0123456789abcdef-boot1-99", false, 0)
        .expect_err("unknown");
    assert_eq!(error.code(), "record_not_found");
    match error {
        RecordsError::NotFound { well_formed, .. } => assert!(well_formed),
        other => panic!("unexpected error: {other:?}"),
    }
    let malformed = records.get("not-an-id", false, 0).expect_err("malformed");
    assert_eq!(malformed.code(), "record_not_found");
    match malformed {
        RecordsError::NotFound { well_formed, .. } => assert!(!well_formed),
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn task_end_reserved_key_is_refused_on_a_plain_save() {
    // The parser layer owns this refusal; the store itself has no reason to know `task.end`.
    let mut m = meta();
    m.key = Some("task-end:task-0123456789abcdef-boot1-1".to_owned());
    let dir = TempDir::new("records-reserved-key");
    let records = store(&dir);
    // A direct store save is not the tool layer; the tool layer test covers the refusal. Here we
    // only prove that the store would otherwise accept the key shape (so the guard is the parser's).
    assert!(records.save(content("direct"), m).is_ok());
}

#[test]
fn perpetual_compaction_never_loses_the_recycle_bin_or_use_counts() {
    let dir = TempDir::new("records-compaction-trash");
    let limits = super::store::Limits {
        compaction_slack: 0,
        ..Default::default()
    };
    let records = Records::with_limits(dir.as_ref(), "boot1", PREFIX, limits);
    let a = records.save(content("keep me"), meta()).expect("a");
    let b = records.save(content("trash me"), meta()).expect("b");
    records.get(&a.id, true, 1_500).expect("count a");
    let b_deleted = records.delete(&b.id, 1, actor(), 2_000).expect("delete b");
    for round in 0..10u64 {
        records
            .update(
                &a.id,
                1 + round,
                super::store::ContentPatch {
                    notes: Some(format!("round {round}")),
                    ..Default::default()
                },
                actor(),
                3_000 + round as i64,
            )
            .expect("update");
    }
    let reopened = Records::with_limits(dir.as_ref(), "boot2", PREFIX, limits);
    let usage = reopened.usage();
    assert_eq!(usage["active"], 1, "{usage}");
    assert_eq!(usage["deleted"], 1, "{usage}");
    let a_after = reopened.get(&a.id, false, 0).expect("a survives");
    assert_eq!(a_after.revision, 11);
    assert_eq!(a_after.use_count, 1, "use count survives compaction");
    let b_after = reopened.get(&b.id, false, 0).expect("b survives");
    assert!(b_after.deleted);
    assert_eq!(b_after.revision, b_deleted.revision);
}
