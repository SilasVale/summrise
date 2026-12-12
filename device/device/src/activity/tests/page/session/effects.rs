//! The effects line and the totals derived from a transaction's own steps.

use super::*;

/// **THE EFFECTS TABLE IS THE CONTRACT.** Each of the ten steps below exercises one row of it:
/// a failed write wrote nothing, a running command still ran while a refused one did not,
/// `monitor.add` watches a port without binding one, and `files.read` and `terminal.*` are not
/// effects at all. The line is the transaction's own steps, all four printed, zero included.
///
/// The real failed-child path is covered through the dispatcher and HTTP route in `http`.
/// This table also retains the accepted provisional count for an allowed running command.
#[test]
fn the_effects_line_is_derived_from_the_transactions_own_steps() {
    let at = BOOT + 10_000;
    let mut audit = Vec::new();
    audit.extend(txn_begin(10, at, "make the importer idempotent", "txn-1"));
    audit.extend([
        tagged_begin(11, at + 1_000, "files.write", Some("path=a.toml"), "txn-1"),
        tagged_end(11, at + 1_100, true, "txn-1"),
        tagged_begin(12, at + 2_000, "files.write", Some("path=b.toml"), "txn-1"),
        tagged_failure(12, at + 2_100, "txn-1"),
        tagged_begin(13, at + 3_000, "files.read", Some("path=a.toml"), "txn-1"),
        tagged_end(13, at + 3_100, true, "txn-1"),
        tagged_begin(14, at + 4_000, "runs.exec", Some("cargo test"), "txn-1"),
        tagged_end(14, at + 4_500, true, "txn-1"),
        // No end line: still running, and it still ran.
        tagged_begin(15, at + 5_000, "runs.exec", Some("cargo fmt"), "txn-1"),
        // The policy denied this command before dispatch.
        denied_call(16, at + 6_000, "runs.exec", "denied", "txn-1")[0].clone(),
        denied_call(16, at + 6_000, "runs.exec", "denied", "txn-1")[1].clone(),
        tagged_begin(17, at + 7_000, "forward.add", None, "txn-1"),
        tagged_end(17, at + 7_100, true, "txn-1"),
        tagged_begin(18, at + 8_000, "monitor.add", None, "txn-1"),
        tagged_end(18, at + 8_100, true, "txn-1"),
        tagged_begin(19, at + 9_000, "browser.open", None, "txn-1"),
        tagged_end(19, at + 9_100, true, "txn-1"),
        tagged_begin(20, at + 10_000, "browser.open", None, "txn-1"),
        tagged_failure(20, at + 10_100, "txn-1"),
    ]);
    let html = page(&ledger(
        audit,
        vec![txn(
            "txn-1",
            "make the importer idempotent",
            Some("session-1"),
            "working",
            at,
        )],
        vec![session_facts("session-1", "the operator", true)],
        None,
    ))
    .into_string();

    assert!(
        html.contains(
            r#"<p class="effects" data-effects="files:1 processes:2 ports:1 windows:1" title="counted from the calls shown in this window">files 1 written · processes 2 run · forwarding rules recorded 1 · windows 1</p>"#
        ),
        "the effects line counts the transaction's own steps by the table: {html}"
    );
    assert!(
        html.contains("Observed in this window: 10 calls · 3 failures · 1 refused"),
        "the observed line counts every step, refusals included: {html}"
    );
}

#[test]
fn an_old_refused_run_reports_execution_uncertainty_without_a_gate_refusal() {
    let at = BOOT + 10_000;
    let audit = vec![
        tagged_begin(11, at, "runs.exec", Some("old command"), "txn-1"),
        tagged_end(11, at + 100, false, "txn-1"),
    ];
    let html = page(&ledger(
        audit,
        vec![txn(
            "txn-1",
            "retained work",
            Some("session-1"),
            "committed",
            at,
        )],
        vec![],
        None,
    ))
    .into_string();
    assert!(
        html.contains("processes 0 confirmed run (1 execution unknown)"),
        "{html}"
    );
    assert!(
        html.contains("Observed in this window: 1 call · 1 failure · 0 refused"),
        "{html}"
    );
}

/// **A DOOR-REFUSED COMMAND DID NOT RUN.** The gate's refusals (`txn_required`,
/// `txn_session_mismatch`, `txn_ended`) deny the begin and never reach the command, and their
/// end carries the gate's `error_kind`, not `"refused"`. `processes` counts what ran, so the
/// denied call is zero processes while the row itself stays drawn.
#[test]
fn a_door_refused_command_is_not_a_process() {
    let at = BOOT + 10_000;
    let mut audit = Vec::new();
    audit.extend(txn_begin(10, at, "publish the release", "txn-1"));
    audit.extend(denied_call(
        11,
        at + 1_000,
        "runs.exec",
        "txn_required",
        "txn-1",
    ));
    let html = page(&ledger(
        audit,
        vec![txn(
            "txn-1",
            "publish the release",
            Some("session-1"),
            "working",
            at,
        )],
        vec![session_facts("session-1", "the operator", true)],
        None,
    ))
    .into_string();

    assert!(
        html.contains(
            "files 0 written · processes 0 run · forwarding rules recorded 0 · windows 0"
        ),
        "a command the gate refused is not a process: {html}"
    );
    assert!(
        html.contains(r#"<div class="step" data-kind="fact" data-status="failed">"#)
            && html.contains("runs.exec"),
        "the refused call is still drawn as its row: {html}"
    );
}

/// **THE TOTALS ARE THE SESSION'S OWN.** Transactions are the selected session's groups; calls
/// and refusals are each retained receipt's totals; files written are the successful writes in
/// the session's groups. There is no port count here: a port is one transaction's effect.
#[test]
fn the_goal_totals_are_the_sessions_own() {
    let at = BOOT + 10_000;
    let mut audit = Vec::new();
    audit.extend(txn_begin(10, at, "fix the parser", "txn-1"));
    audit.extend(txn_begin(20, at + 30_000, "verify the suite", "txn-2"));
    audit.extend([
        tagged_begin(11, at + 1_000, "files.write", Some("path=a.toml"), "txn-1"),
        tagged_end(11, at + 1_100, true, "txn-1"),
    ]);
    let mut first = txn(
        "txn-1",
        "fix the parser",
        Some("session-1"),
        "committed",
        at,
    );
    first.calls = 2;
    first.failures = 1;
    let mut second = txn(
        "txn-2",
        "verify the suite",
        Some("session-1"),
        "committed",
        at + 30_000,
    );
    second.calls = 2;
    second.failures = 2;
    second.refusals = 1;
    let html = page(&ledger(
        audit,
        vec![first, second],
        vec![session_facts("session-1", "the operator", true)],
        None,
    ))
    .into_string();

    assert!(
        html.contains(
            r#"<p class="goal-totals" title="calls, failures and refusals are the receipts' totals; files written are the successful `files.write` calls in this window."><span class="goal-totals-label">Session totals</span> — 2 transactions · 4 calls · 3 failures · 1 refused · 1 file written</p>"#
        ),
        "the totals are the session's receipts and its own effects: {html}"
    );
}

/// **ONE CALL IS ONE CALL EVERYWHERE.** Every count site in the module speaks one plural rule;
/// the label-first effects line is the only deliberate exception.
#[test]
fn one_call_is_one_call_everywhere() {
    let at = BOOT + 10_000;
    let mut audit = Vec::new();
    audit.extend(txn_begin(10, at, "fix the parser", "txn-1"));
    audit.extend([
        tagged_begin(11, at + 1_000, "runs.exec", Some("cargo test"), "txn-1"),
        tagged_end(11, at + 1_100, false, "txn-1"),
        begin(30, at + 2_000, "files.list", None),
        end(30, at + 2_100, true, None),
    ]);
    let mut only = txn("txn-1", "fix the parser", Some("session-1"), "working", at);
    only.calls = 1;
    only.failures = 1;
    only.refusals = 0;
    let html = page(&ledger(
        audit,
        vec![only],
        vec![session_facts("session-1", "the operator", true)],
        None,
    ))
    .into_string();

    for line in [
        "1 failure so far · 0 refused",
        "1 transaction · 1 call",
        "1 row with no transaction",
    ] {
        assert!(html.contains(line), "the page says {line}: {html}");
    }
    for wrong in [
        "1 calls",
        "1 failures",
        "1 rows",
        "1 transactions",
        "1 files",
        "1 refusals",
    ] {
        assert!(!html.contains(wrong), "the page says {wrong}: {html}");
    }
}
