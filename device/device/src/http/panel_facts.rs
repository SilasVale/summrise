//! The panel page's facts: one read of every source `/api/panel` answers from.
//!
//! [`panel_facts`] gathers the state document, the bounded audit tail, the console link and the
//! session/transaction projections for the rendered page. The page handler and the panel reads
//! call it; the router in [`crate::http`] mounts them.

use super::*;

/// Read every fact the rendered panel shows, from the same sources `/api/panel` reads. One read
/// per request: a browser reload is a fresh look at the machine, and nothing is cached in between.
pub(super) fn panel_facts(app: &AppState) -> panel::PanelFacts {
    let state = app
        .store
        .load()
        .ok()
        .and_then(|state| serde_json::to_value(state).ok());
    // One bounded read of the device's own audit feeds both the Timeline and the older "Recent
    // events" table. The table shows the last ten of those lines, exactly the tail it showed before;
    // a failed read is still the empty table, while the Timeline says the audit could not be read.
    let (events, audit, audit_truncated) =
        match read_audit_tail(&app.data.join("events.jsonl"), panel::TIMELINE_LINES) {
            Ok(tail) => {
                let start = tail.lines.len().saturating_sub(EVENT_TAIL);
                let events = tail.lines[start..].to_vec();
                (events, Some(tail.lines), tail.truncated)
            }
            Err(_) => (Vec::new(), None, false),
        };
    let data_dir = app.data.display().to_string();
    let (token_file, token_command) = panel::token_facts(&data_dir);
    let console_url = std::fs::read_to_string(app.data.join("console.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|value| {
            value
                .get("url")
                .and_then(serde_json::Value::as_str)
                .filter(|url| !url.is_empty())
                .map(str::to_owned)
        });
    let rendered_at_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0);

    let txns = txn_facts(app, audit.as_deref(), rendered_at_ms);
    let sessions = session_facts(app, audit.as_deref(), &txns);
    panel::PanelFacts {
        version: app.release.version.clone(),
        channel: app.release.channel.clone(),
        sha256: app.release.sha256.clone(),
        pid: std::process::id(),
        data_dir,
        mcp_endpoint: format!("http://127.0.0.1:{}/mcp", app.port),
        token_file,
        token_command,
        state,
        events,
        audit,
        audit_truncated,
        console_attempt: crate::console::last_attempt(),
        console_url,
        sessions,
        txns,
        panel_token: app.panel_token.clone(),
    }
}
