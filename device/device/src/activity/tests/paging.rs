//! The bounded paging window: page sizes, cursors and the counts of a window.

use super::*;

/// The controller's running-B case: the first page shows B running. B then ends while C and D
/// begin before the next poll. With a new-begin page size of two, that poll must return C and D
/// and still carry B's late end; otherwise B stays "running" forever because D's begin moved
/// the cursor past B's end.
#[test]
fn overlapping_calls_keep_the_next_page_and_deliver_a_late_end() {
    let at = BOOT + 1_000;

    // The audit as the first page saw it: A finished, B still running.
    let first_audit = vec![
        begin(1, at, "files.read", None),
        end(1, at + 100, true, None),
        begin(2, at + 1_000, "runs.exec", Some("slow")),
    ];
    let first_calls = rows(&first_audit, at + 1_500, BOOT);
    let first = page_of(&first_calls, Some(0), 2, BOOT, false);
    assert_eq!(
        first.rows.iter().map(|row| row.id).collect::<Vec<_>>(),
        [1, 2],
        "the first page is A and the running B"
    );
    let b = first
        .rows
        .iter()
        .find(|row| row.id == 2)
        .expect("B is on the first page");
    assert!(b.running, "B is running on the first page");
    assert!(b.end_seq.is_none(), "B has no end yet");
    let after = first.next;
    assert_eq!(after, first_calls[1].seq, "next is B's begin");

    // The audit at the next poll: B ended late, after C and D had begun.
    let later_audit = vec![
        begin(1, at, "files.read", None),
        end(1, at + 100, true, None),
        begin(2, at + 1_000, "runs.exec", Some("slow")),
        begin(3, at + 2_000, "files.read", None),
        end(3, at + 2_100, true, None),
        begin(4, at + 3_000, "terminal.write", None),
        end(4, at + 3_100, true, None),
        end(2, at + 8_000, true, None),
    ];
    let calls = rows(&later_audit, at + 20_000, BOOT);
    let second = page_of(&calls, Some(after), 2, BOOT, false);
    let ids: Vec<u64> = second.rows.iter().map(|row| row.id).collect();
    let new_begins = second.rows.iter().filter(|row| row.seq > after).count();
    assert_eq!(
        new_begins, 2,
        "limit bounds the new begins; C and D both fit: {ids:?}"
    );
    assert!(
        second.rows.len() > 2,
        "B's late end is outside the new-begin page size: {ids:?}"
    );
    assert!(
        ids.contains(&3) && ids.contains(&4),
        "C and D are not lost: {ids:?}"
    );
    let b = second
        .rows
        .iter()
        .find(|row| row.id == 2)
        .expect("B's late end is delivered");
    assert_eq!(b.status, "ok", "B is no longer running");
    assert!(
        b.end_seq.is_some_and(|end| end > after),
        "B's end is why the row is re-delivered"
    );
    assert_eq!(
        second.next, calls[3].seq,
        "the cursor advances to D's begin"
    );
    assert!(
        !second.more,
        "exactly the two new begins fit the new-begin page size"
    );
}

#[test]
fn the_page_size_is_clamped_to_one_and_two_hundred() {
    let mut audit = Vec::with_capacity(500);
    for index in 0..250u64 {
        let at = BOOT + index * 1_000;
        audit.push(begin(index, at, "files.list", None));
        audit.push(end(index, at + 100, true, None));
    }
    let calls = rows(&audit, BOOT + 300_000, BOOT);
    assert_eq!(calls.len(), 250);

    let newest_one = page_of(&calls, None, 0, BOOT, false);
    assert_eq!(newest_one.rows.len(), 1, "limit 0 clamps up to 1");
    assert_eq!(
        newest_one.rows[0].id, 249,
        "no cursor returns the newest rows"
    );
    assert!(newest_one.more, "older rows remain");

    let all = page_of(&calls, None, 999, BOOT, false);
    assert_eq!(all.rows.len(), 200, "limit 999 clamps down to 200");
    assert_eq!(all.rows.first().map(|row| row.id), Some(50));
    assert_eq!(all.rows.last().map(|row| row.id), Some(249));
    assert!(all.more, "the 50 older rows are behind the page");
    assert_eq!(all.counts.total, 250, "the counts cover the whole window");
}

#[test]
fn the_activity_counts_say_they_are_the_window() {
    let html = page(&transcript(vec![], NOW)).into_string();

    assert!(
        html.contains(r#"data-window="last 200""#),
        "the counts carry their window: {html}"
    );
    assert!(
        html.contains(r##"<a href="#all-activity">last 200 audit lines</a>"##),
        "the machine line says the counts are the window and links to the call list: {html}"
    );
    assert!(
        html.contains("These counts cover the newest 200 audit lines"),
        "the title explains the window: {html}"
    );
    assert!(
        html.contains("machine-wide · "),
        "the subtitle names its scope instead of posing as the document's total: {html}"
    );
    assert!(
        html.contains(
            r##"machine-wide · <a href="#all-activity">last 200 audit lines</a> · <b data-count-total="0">0</b> calls · <b data-count-failed="0">0</b> failed"##
        ),
        "the machine line prints each number once, then its noun: {html}"
    );
}

/// A refused ending (`error_kind = "refused"`) is a failure the page says it observed; a printed
/// "0 refused" beside it was a number nothing derived.
#[test]
fn a_refused_end_is_counted_in_the_window() {
    let at = BOOT + 10_000;
    let audit = vec![
        tagged_begin(
            11,
            at + 1_000,
            "terminal.run",
            Some("session=session-1"),
            "txn-1",
        ),
        tagged_end(11, at + 1_500, false, "txn-1"),
    ];
    let txns = vec![txn(
        "txn-1",
        "fix the parser",
        Some("session-1"),
        "working",
        at,
    )];
    let html = page(&ledger(audit, txns, vec![], None)).into_string();

    assert!(
        html.contains("Observed in this window: 1 call · 1 failure · 1 refused"),
        "the refused end is counted where the page prints the window: {html}"
    );
}

/// The secondary section's `data-unknown` is the count of the rows it holds, not the row count of
/// its loose list alone, and `.ledger-unattributed` counts only its own rows.
#[test]
fn the_unattributed_count_is_the_rows_it_lists() {
    let at = BOOT + 10_000;
    let audit = vec![
        tagged_begin(11, at + 1_000, "mystery.tool", None, "txn-1"),
        tagged_end(11, at + 1_100, true, "txn-1"),
        begin(21, at + 2_000, "mystery.loose", None),
        end(21, at + 2_100, true, None),
        begin(22, at + 3_000, "files.list", None),
        end(22, at + 3_100, true, None),
    ];
    let txns = vec![txn("txn-1", "fix the parser", None, "working", at)];
    let html = page(&ledger(audit, txns, vec![], None)).into_string();

    assert!(
        html.contains(
            r#"class="older-activity" data-group="older" data-transactions="1" data-unknown="2""#
        ),
        "the section's total counts the unknown row inside its machine transaction too: {html}"
    );
    assert!(
        html.contains(r#"class="ledger-unattributed" data-unknown="1""#),
        "the unattributed section counts only its own row: {html}"
    );
}

/// A late `end` updates the row keyed by id in place; it never appends a second row, and the
/// polled page re-delivers that one row with its outcome and join key intact.
#[test]
fn a_late_end_updates_the_row_in_place_by_id() {
    let at = BOOT + 1_000;
    let mut begin_line = begin(42, at, "runs.exec", Some("command=echo hi"));
    begin_line["call"] = json!("call-42");
    let first = rows(&[begin_line.clone()], at + 500, BOOT);
    assert_eq!(first.len(), 1);
    assert!(first[0].running, "no end yet, so the row is running");
    assert!(first[0].end_seq.is_none());

    let mut later = vec![begin_line];
    later.push(end(42, at + 2_000, true, None));
    let second = rows(&later, at + 3_000, BOOT);
    assert_eq!(
        second.len(),
        1,
        "the late end updates in place, it does not add a row"
    );
    assert_eq!(second[0].id, 42);
    assert!(!second[0].running);
    assert_eq!(second[0].status, "ok");
    assert!(second[0].end_seq.is_some_and(|seq| seq > first[0].seq));
    assert_eq!(second[0].call.as_deref(), Some("call-42"));

    let page = page_of(&second, Some(first[0].seq), DEFAULT_LIMIT, BOOT, false);
    assert_eq!(
        page.rows.iter().filter(|row| row.id == 42).count(),
        1,
        "the poll carries one row for the id"
    );
    assert_eq!(page.rows[0].status, "ok");
}

/// The caps, cursor spelling and `***` redaction are contractual; the new fields must not move
/// any of them. `summarize_args` is the device's redactor, exercised through the row seam.
#[test]
fn caps_cursor_and_redaction_stay_byte_identical() {
    assert_eq!(MAX_ROWS, 200);
    assert_eq!(DEFAULT_LIMIT, 50);
    assert_eq!(SEQ_STRIDE, 1_000);
    assert_eq!(cursor_string(BOOT, 42), format!("{BOOT}.42"));
    assert_eq!(parse_cursor(&cursor_string(BOOT, 42)), Some((BOOT, 42)));

    let secret = "srm_secret_1234567890";
    let mut args = serde_json::Map::new();
    args.insert(
        "command".to_owned(),
        json!(format!("echo {secret} --token=abcdef")),
    );
    let summary = crate::mcp::summarize_args("runs.exec", &args).expect("a redacted summary");
    assert!(
        summary.contains("***"),
        "the redactor hides the secret: {summary}"
    );
    assert!(!summary.contains(secret));
    let mut begin_line = begin(9, BOOT + 1_000, "runs.exec", Some(&summary));
    begin_line["call"] = json!("call-9");
    let rows = rows(&[begin_line], BOOT + 1_500, BOOT);
    let wire = serde_json::to_string(&rows[0]).unwrap();
    assert!(wire.contains("***"), "the row keeps the redaction: {wire}");
    assert!(
        !wire.contains(secret),
        "the row never echoes the secret: {wire}"
    );
}
