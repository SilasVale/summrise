//! The Operations live view: a filtered slice of the already session-isolated workspace projection.
//!
//! Attributing a call to a Session happens once, in the Activity Contract V1 projection. This module
//! never reads a transaction, an argument or a URL to decide ownership; it only keeps the operation
//! families whose summaries Task 4 made human-readable.

use crate::panel::PanelFacts;
use crate::panel_workspace::{self, WORKSPACE_EVENTS};

/// The bounded Operations feed's row cap, inherited from the workspace window.
pub(crate) const OPS_MAX_ROWS: usize = WORKSPACE_EVENTS;

/// The Task 4 operation families. Other tools stay in the activity stream and are never promoted
/// into this view just because their name looks interesting.
const OPERATION_PREFIXES: [&str; 5] = ["runs.", "forward.", "monitor.", "screen.", "state."];

fn is_operation(tool: &str) -> bool {
    OPERATION_PREFIXES
        .iter()
        .any(|prefix| tool.starts_with(prefix))
}

/// One human-readable operation. Arguments and source boot are deliberately absent: the row carries
/// only the Task 4 summary, the honest status and the v1 identity fields.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct OperationSummary {
    pub(crate) id: u64,
    pub(crate) at_ms: u64,
    pub(crate) time: String,
    pub(crate) tool: String,
    pub(crate) group: String,
    pub(crate) summary: String,
    pub(crate) status: String,
    pub(crate) session: Option<String>,
    pub(crate) txn: Option<String>,
    pub(crate) outcome: String,
    pub(crate) key: String,
}

/// The Operations view's wire contract. `missing_session` is explicit even when zero rows are shown:
/// "nothing here" and "no such Session" are different answers.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct OperationsView {
    pub(crate) schema_version: u32,
    pub(crate) session: Option<String>,
    pub(crate) machine_work: bool,
    pub(crate) missing_session: bool,
    pub(crate) operations: Vec<OperationSummary>,
    /// The bounded workspace window was clipped; a filtered view can therefore be shorter than the
    /// cap while older operations still exist.
    pub(crate) truncated: bool,
}

/// Project the already session-isolated workspace window into the bounded Operations view.
///
/// Attribution, status, summaries, boot-scoped keys and ordering all come from `panel_workspace`;
/// this function only selects the Task 4 families and trims the wire shape. No transaction or
/// argument is examined here, so no session can be re-derived or substituted. The workspace supplies
/// the full 50-event window; `limit` caps the operation rows themselves, so a small page cannot be
/// emptied by a newer non-operation event.
pub(crate) fn project(
    facts: &PanelFacts,
    requested: Option<&str>,
    limit: usize,
    source_boot: &str,
) -> OperationsView {
    let limit = limit.clamp(1, OPS_MAX_ROWS);
    let view = panel_workspace::project(facts, requested, OPS_MAX_ROWS, source_boot);
    let mut operations: Vec<OperationSummary> = view
        .events
        .into_iter()
        .filter(|event| is_operation(&event.tool))
        .map(|event| OperationSummary {
            id: event.id,
            at_ms: event.at_ms,
            time: event.time,
            tool: event.tool,
            group: event.group,
            summary: event.summary,
            status: event.status,
            session: event.session,
            txn: event.txn,
            outcome: event.outcome,
            key: event.key,
        })
        .collect();
    let truncated = view.truncated || operations.len() > limit;
    operations.truncate(limit);
    OperationsView {
        schema_version: view.schema_version,
        session: view.selected_session,
        machine_work: view.machine_work,
        missing_session: view.missing_session,
        operations,
        truncated,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panel::{PanelFacts, TxnFact};
    use serde_json::json;

    const AT: u64 = 1_761_566_400_000;
    const TEST_BOOT: &str = "test-boot-ops";

    fn facts() -> PanelFacts {
        PanelFacts {
            version: "test".to_owned(),
            channel: "test".to_owned(),
            sha256: "test".to_owned(),
            pid: 1,
            data_dir: "/tmp/summrise-test".to_owned(),
            mcp_endpoint: "http://127.0.0.1:18080/mcp".to_owned(),
            token_file: "/tmp/summrise-test/panel-token".to_owned(),
            token_command: "cat /tmp/summrise-test/panel-token".to_owned(),
            state: None,
            events: Vec::new(),
            audit: Some(Vec::new()),
            audit_truncated: false,
            console_attempt: None,
            console_url: None,
            sessions: Vec::new(),
            txns: Vec::new(),
            panel_token: "test-panel-token".to_owned(),
        }
    }

    fn begin(id: u64, at: u64, tool: &str, txn: Option<&str>, decision: &str) -> serde_json::Value {
        json!({
            "id": id,
            "ts_ms": at,
            "event": "begin",
            "tool": tool,
            "decision": decision,
            "args": "url=https://private.test/panel-token",
            "transport": "loopback",
            "txn": txn,
        })
    }

    fn end(id: u64, at: u64, ok: bool, outcome: &str) -> serde_json::Value {
        json!({
            "id": id,
            "ts_ms": at,
            "event": "end",
            "ok": ok,
            "outcome": outcome,
        })
    }

    fn txn(id: &str, session: Option<&str>, work: Option<&str>) -> TxnFact {
        TxnFact {
            id: id.to_owned(),
            session: session.map(str::to_owned),
            work_session: work.map(str::to_owned),
            state: "working".to_owned(),
            started_at_ms: AT,
            retained: true,
            ..TxnFact::default()
        }
    }

    #[test]
    fn panel_ops_keeps_only_task_four_families_with_exact_summary_and_status() {
        let mut facts = facts();
        facts.audit = Some(vec![
            begin(1, AT, "runs.exec", None, "allow"),
            end(1, AT + 1, true, "exit 0"),
            begin(2, AT + 2, "monitor.probe", None, "allow"),
            end(2, AT + 3, false, "connection refused"),
            begin(3, AT + 4, "screen.capture", None, "deny"),
            begin(4, AT + 5, "state.get", None, "unknown"),
            end(4, AT + 6, true, "ok"),
            begin(5, AT + 7, "browser.open", None, "allow"),
            end(5, AT + 8, true, "opened"),
            begin(6, AT + 9, "plugin.inspect", None, "unknown"),
            end(6, AT + 10, true, "inspected"),
        ]);

        let view = project(&facts, Some("machine"), 50, TEST_BOOT);
        let actual: Vec<(&str, &str, &str)> = view
            .operations
            .iter()
            .map(|op| (op.tool.as_str(), op.summary.as_str(), op.status.as_str()))
            .collect();
        assert_eq!(
            actual,
            vec![
                ("state.get", "Read device state", "unknown"),
                ("screen.capture", "Captured the screen", "refused"),
                ("monitor.probe", "Probed an endpoint", "failed"),
                ("runs.exec", "Ran a command", "ok"),
            ],
            "only the Task 4 operation families are shown, newest first, with honest status"
        );
        assert!(view.machine_work);
        assert_eq!(view.session, None);
        assert!(!view.missing_session);
        assert!(!view.truncated);

        let wire = serde_json::to_value(&view).unwrap();
        let fields: std::collections::BTreeSet<_> = wire
            .as_object()
            .expect("operations view object")
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            fields,
            std::collections::BTreeSet::from([
                "schema_version",
                "session",
                "machine_work",
                "missing_session",
                "operations",
                "truncated",
            ])
        );
        let row_fields: std::collections::BTreeSet<_> = wire["operations"][0]
            .as_object()
            .expect("operation row object")
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            row_fields,
            std::collections::BTreeSet::from([
                "id", "at_ms", "time", "tool", "group", "summary", "status", "session", "txn",
                "outcome", "key",
            ])
        );
        let text = wire.to_string();
        assert!(
            !text.contains("private.test"),
            "argument text is not exposed"
        );
        assert!(!text.contains("panel-token"), "no token is exposed");
        assert!(
            !text.contains("/tmp/summrise-test"),
            "no host path is exposed"
        );
    }

    #[test]
    fn panel_ops_inherits_workspace_session_isolation_without_deriving_it() {
        let work = "work-bee001-1";
        let mut facts = facts();
        facts.txns = vec![
            txn("txn-a", Some("session-a"), None),
            txn("txn-w", None, Some(work)),
        ];
        facts.audit = Some(vec![
            begin(1, AT, "runs.exec", Some("txn-a"), "allow"),
            end(1, AT + 1, true, "a"),
            begin(2, AT + 2, "runs.exec", Some("txn-w"), "allow"),
            end(2, AT + 3, true, "w"),
            begin(3, AT + 4, "forward.list", None, "allow"),
            end(3, AT + 5, true, "machine"),
            // A browser call in the same transaction is not an operation row.
            begin(4, AT + 6, "browser.open", Some("txn-a"), "allow"),
            end(4, AT + 7, true, "opened"),
        ]);

        let selected = project(&facts, Some("session-a"), 50, TEST_BOOT);
        assert_eq!(selected.session.as_deref(), Some("session-a"));
        assert_eq!(selected.operations.len(), 1);
        assert_eq!(selected.operations[0].session.as_deref(), Some("session-a"));
        assert_eq!(selected.operations[0].txn.as_deref(), Some("txn-a"));

        let worked = project(&facts, Some(work), 50, TEST_BOOT);
        assert_eq!(worked.session.as_deref(), Some(work));
        assert_eq!(worked.operations.len(), 1);
        assert_eq!(worked.operations[0].session.as_deref(), Some(work));

        let machine = project(&facts, Some("machine"), 50, TEST_BOOT);
        assert!(machine.machine_work);
        assert_eq!(machine.operations.len(), 1);
        assert_eq!(machine.operations[0].session, None);

        let unknown = project(&facts, Some("work-deadbeef-999"), 50, TEST_BOOT);
        assert!(unknown.missing_session);
        assert!(
            unknown.operations.is_empty(),
            "no other Session is substituted"
        );
    }

    #[test]
    fn panel_ops_clamps_the_limit_to_the_bounded_window() {
        let mut facts = facts();
        let mut audit = Vec::new();
        for id in 1..=60u64 {
            audit.push(begin(id, AT + id * 10, "runs.list", None, "allow"));
            audit.push(end(id, AT + id * 10 + 1, true, "listed"));
        }
        facts.audit = Some(audit);

        let too_many = project(&facts, Some("machine"), 999, TEST_BOOT);
        assert_eq!(too_many.operations.len(), 50);
        assert!(too_many.truncated);
        assert_eq!(
            too_many.operations[0].key,
            format!("{TEST_BOOT}:60"),
            "the window is newest-first"
        );

        let too_few = project(&facts, Some("machine"), 0, TEST_BOOT);
        assert_eq!(
            too_few.operations.len(),
            1,
            "a zero limit cannot hide every row"
        );
        let one = project(&facts, Some("machine"), 1, TEST_BOOT);
        assert_eq!(one.operations.len(), 1);
    }
}
