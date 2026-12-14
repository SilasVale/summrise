//! The ingress audit rows a dialed call leaves on this device.
//!
//! Moved verbatim out of `ops_console.rs`; both rows are re-exported from the parent so
//! `crate::ops_console::ingress_row` and `ingress_refused_row` keep their paths.

/// Write the one ingress/routing audit row a dialed call leaves at the caller.
///
/// It is deliberately a single `begin` line with no end: the caller is not the authorization
/// point, so there is no decision to close. `decision` is `defer` (never `allow`/`deny`) and the
/// target's own admission pass writes the call's real begin/end pair. `call` is the shared request
/// id a reader joins this row to the target's record with, and `target` is the peer the route
/// names - never a workspace id or a device label.
pub(crate) async fn ingress_row(audit: &crate::mcp::Audit, target: &str, call: &str) -> bool {
    let id = audit.next_id();
    audit
        .begin_traced(
            id,
            crate::http::now_ms(),
            "mesh.dial",
            "defer",
            crate::mcp::Arrival::Mesh,
            Some(target),
            None,
            None,
            None,
            Some(call),
            false,
        )
        .await
}

/// One ingress row for a dial this device refused before it opened anything: the closed reason
/// travels in the row, and no device call was made.
pub(crate) async fn ingress_refused_row(
    audit: &crate::mcp::Audit,
    target: &str,
    call: &str,
    reason: &'static str,
) -> bool {
    audit
        .begin_refused(
            "mesh.dial",
            reason,
            crate::mcp::Arrival::Mesh,
            Some(target),
            Some(call),
        )
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_ingress_row_is_one_deferred_routing_line() {
        let dir = crate::test_support::TempDir::new("ops-ingress");
        let audit = crate::mcp::Audit::new(dir.as_ref());
        let target = "cd".repeat(32);

        assert!(ingress_row(&audit, &target, "call-77").await);

        let contents =
            std::fs::read_to_string(dir.join("events.jsonl")).expect("the ingress row is written");
        let lines: Vec<serde_json::Value> = contents
            .lines()
            .map(|line| serde_json::from_str(line).expect("an audit line is JSON"))
            .collect();
        assert_eq!(lines.len(), 1, "one row, no end line: {lines:?}");
        assert_eq!(lines[0]["event"], "begin");
        assert_eq!(lines[0]["tool"], "mesh.dial");
        assert_eq!(lines[0]["decision"], "defer");
        assert_eq!(lines[0]["transport"], "mesh");
        assert_eq!(lines[0]["peer"], target);
        assert_eq!(lines[0]["call"], "call-77");
    }
}
