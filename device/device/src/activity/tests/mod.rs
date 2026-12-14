//! The activity module's tests: the row model, the paging window and the rendered document.

use super::*;
use crate::activity_contract::{
    CallStatus, CanonicalActivityRecordV1, ResourceGroup, TimeFormatter, WorkspaceProfileAdapter,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;

mod page;
mod paging;
mod row_model;

const BOOT: u64 = 1_761_566_400_000;
const NOW: u64 = BOOT + 600_000;
#[derive(Deserialize)]
struct ActivityProfileFixture {
    canonical: CanonicalActivityRecordV1,
    time_labels: BTreeMap<String, ActivityTimeLabel>,
    expected_activity: Value,
}
#[derive(Clone, Deserialize)]
struct ActivityTimeLabel {
    time: String,
    date_time: String,
}
struct ActivityFixtureTimeFormatter(BTreeMap<u64, ActivityTimeLabel>);

impl ActivityFixtureTimeFormatter {
    fn from_labels(labels: &BTreeMap<String, ActivityTimeLabel>) -> Self {
        Self(
            labels
                .iter()
                .map(|(at_ms, label)| (at_ms.parse::<u64>().unwrap(), label.clone()))
                .collect(),
        )
    }
}
impl TimeFormatter for ActivityFixtureTimeFormatter {
    fn time(&self, at_ms: u64) -> Option<String> {
        self.0.get(&at_ms).map(|label| label.time.clone())
    }

    fn date_time(&self, at_ms: u64) -> Option<String> {
        self.0.get(&at_ms).map(|label| label.date_time.clone())
    }
}
fn transcript(audit: Vec<Value>, now: u64) -> ActivityFacts {
    ActivityFacts {
        audit: Some(audit),
        truncated: false,
        now_ms: now,
        boot: BOOT,
        panel_token: "0123456789abcdef".repeat(4),
        txns: Vec::new(),
        sessions: Vec::new(),
        selected_txn: None,
        selected_session: None,
        host: "DESKTOP-9VH92BJ".to_owned(),
        version: "2.0.15".to_owned(),
        channel: "canary".to_owned(),
    }
}
fn begin(id: u64, at: u64, tool: &str, args: Option<&str>) -> Value {
    json!({
        "id": id,
        "ts_ms": at,
        "event": "begin",
        "tool": tool,
        "decision": "allow",
        "transport": "loopback",
        "args": args,
    })
}
fn end(id: u64, at: u64, ok: bool, run_id: Option<&str>) -> Value {
    json!({
        "id": id,
        "ts_ms": at,
        "event": "end",
        "ok": ok,
        "error_kind": if ok { None } else { Some("refused") },
        "transport": "loopback",
        "run_id": run_id,
    })
}
/// A transaction as the registry answers it, for a ledger that has a live record.
fn txn(
    id: &str,
    purpose: &str,
    session: Option<&str>,
    state: &str,
    started: u64,
) -> panel::TxnFact {
    panel::TxnFact {
        id: id.to_owned(),
        purpose: purpose.to_owned(),
        author: "the install door".to_owned(),
        session: session.map(str::to_owned),
        work_session: None,
        state: state.to_owned(),
        reason: None,
        started_at_ms: started,
        ended_at_ms: (state != "working").then_some(started + 60_000),
        calls: 2,
        failures: 0,
        refusals: 0,
        duration_ms: 60_000,
        retained: true,
    }
}
fn session_facts(id: &str, holder: &str, alive: bool) -> panel::SessionFacts {
    panel::SessionFacts {
        kind: "pty".to_owned(),
        shell: "bash".to_owned(),
        id: id.to_owned(),
        holder: holder.to_owned(),
        goal: None,
        goal_by: None,
        open_txn: None,
        open_purpose: None,
        last_call: None,
        last_call_at_ms: None,
        alive,
    }
}
/// A live session with a goal, for the page whose title is that goal.
fn session_with_goal(id: &str, holder: &str, goal: &str, by: &str) -> panel::SessionFacts {
    let mut session = session_facts(id, holder, true);
    session.goal = Some(goal.to_owned());
    session.goal_by = Some(by.to_owned());
    session
}
/// Facts for the ledger: the audit tail, the registry's transactions, the live sessions and
/// the transaction `?txn` selected.
fn ledger(
    audit: Vec<Value>,
    txns: Vec<panel::TxnFact>,
    sessions: Vec<panel::SessionFacts>,
    selected: Option<&str>,
) -> ActivityFacts {
    ActivityFacts {
        audit: Some(audit),
        truncated: false,
        now_ms: NOW,
        boot: BOOT,
        panel_token: "0123456789abcdef".repeat(4),
        txns,
        sessions,
        selected_txn: selected.map(str::to_owned),
        selected_session: None,
        host: "DESKTOP-9VH92BJ".to_owned(),
        version: "2.0.15".to_owned(),
        channel: "canary".to_owned(),
    }
}
/// A begin line tagged with its transaction, as the device writes it for a call.
fn tagged_begin(id: u64, at: u64, tool: &str, args: Option<&str>, txn: &str) -> Value {
    json!({
        "id": id,
        "ts_ms": at,
        "event": "begin",
        "tool": tool,
        "decision": "allow",
        "transport": "loopback",
        "args": args,
        "txn": txn,
    })
}
/// An end line tagged with its transaction.
fn tagged_end(id: u64, at: u64, ok: bool, txn: &str) -> Value {
    json!({
        "id": id,
        "ts_ms": at,
        "event": "end",
        "ok": ok,
        "error_kind": if ok { None } else { Some("refused") },
        "transport": "loopback",
        "txn": txn,
    })
}
/// A failed end that was attempted, not refused: the call ran and failed.
fn tagged_failure(id: u64, at: u64, txn: &str) -> Value {
    json!({
        "id": id,
        "ts_ms": at,
        "event": "end",
        "ok": false,
        "error_kind": "tool_failed",
        "transport": "loopback",
        "txn": txn,
    })
}
/// A call the gate refused before it ran: the begin carries `decision: "deny"` and the end the
/// gate's own `error_kind`, which is never `"refused"`.
fn denied_call(id: u64, at: u64, tool: &str, error_kind: &str, txn: &str) -> [Value; 2] {
    [
        json!({
            "id": id,
            "ts_ms": at,
            "event": "begin",
            "tool": tool,
            "decision": "deny",
            "transport": "loopback",
            "txn": txn,
        }),
        json!({
            "id": id,
            "ts_ms": at + 100,
            "event": "end",
            "ok": false,
            "error_kind": error_kind,
            "transport": "loopback",
            "txn": txn,
        }),
    ]
}
/// The `txn.begin` pair: its begin line carries the purpose, its end line the minted id.
fn txn_begin(id: u64, at: u64, purpose: &str, txn: &str) -> [Value; 2] {
    [
        json!({
            "id": id,
            "ts_ms": at,
            "event": "begin",
            "tool": "txn.begin",
            "decision": "allow",
            "transport": "loopback",
            "args": format!("purpose={purpose}"),
        }),
        json!({
            "id": id,
            "ts_ms": at + 5,
            "event": "end",
            "ok": true,
            "outcome": "started",
            "transport": "loopback",
            "txn": txn,
        }),
    ]
}
/// One `<article>` row, for assertions about its own attributes.
fn row(html: &str, id: u64) -> String {
    let marker = format!(r#"data-id="{id}""#);
    let at = html.find(&marker).expect("the row exists");
    let start = html[..at].rfind("<article").expect("the row opens");
    let close = "</article>";
    let end = html[start..].find(close).expect("the row closes") + start + close.len();

    html[start..end].to_owned()
}
/// The receipt's declared ending and the device's own counts, as the drift rule reads them.
fn reading(state: &str, calls: u64, failures: u64, refusals: u64) -> ReceiptReading<'_> {
    ReceiptReading {
        state,
        calls,
        failures,
        refusals,
        retained: true,
    }
}
/// The receipt's drift element, when the page drew one.
fn receipt_drift(html: &str) -> Option<String> {
    let open = r#"<p class="receipt-drift">"#;
    let start = html.find(open)?;
    let close = html[start..].find("</p>")? + start + "</p>".len();
    Some(html[start..close].to_owned())
}
/// The page's own stylesheet, out of the rendered document.
fn css_of(html: &str) -> &str {
    let start = html.find("<style>").expect("the page carries its sheet") + "<style>".len();
    let end = html[start..].find("</style>").expect("the sheet closes") + start;
    &html[start..end]
}
/// One rule by its opening selector: the declarations between its `{` and `}`, inclusive.
fn rule<'a>(css: &'a str, selector: &str) -> &'a str {
    let at = css
        .find(selector)
        .unwrap_or_else(|| panic!("the sheet styles {selector}: {css}"));
    let open = css[at..].find('{').expect("the rule opens") + at;
    let close = css[open..].find('}').expect("the rule closes") + open;
    &css[at..=close]
}
/// The forced-colors fallback block, by its media query.
fn forced_colors(css: &str) -> &str {
    let at = css
        .find("@media (forced-colors: active)")
        .expect("the sheet has a forced-colors fallback");
    let open = css[at..].find('{').expect("the media opens") + at;
    let close = css[open..].rfind('}').expect("the media closes") + open;
    &css[at..=close]
}
/// The rendered session ledger, from `#ledger` to the secondary section (or the transcript when
/// the page has no secondary section).
fn session_ledger_of(html: &str) -> &str {
    let start = html
        .find(r#"id="ledger""#)
        .expect("the session's ledger is drawn");
    let end = html
        .find(r#"class="older-activity""#)
        .or_else(|| html.find(r#"class="transcript""#))
        .expect("the document continues after the ledger");
    &html[start..end]
}
/// The rendered `<header class="activity-head">` element, for the identity line's assertions.
fn header_of(html: &str) -> &str {
    let start = html
        .find(r#"<header class="activity-head local-topbar""#)
        .expect("the page draws its identity header");
    let end =
        html[start..].find("</header>").expect("the header closes") + start + "</header>".len();
    &html[start..end]
}
