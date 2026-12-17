//! The panel page's facts: one read of every source `/api/panel` answers from.
//!
//! [`panel_facts`] gathers the state document, the bounded audit tail, the retired hub origin
//! (always `None` in 2.2.0) and the session/transaction projections for the rendered page. The
//! page handler and the panel reads call it; the router in [`crate::http`] mounts them.

use super::*;

/// Read every fact the rendered panel shows, from the same sources `/api/panel` reads. One read
/// per request: a browser reload is a fresh look at the machine, and nothing is cached in between.
pub(super) fn panel_facts(app: &AppState) -> panel::PanelFacts {
    // One bounded read of the device's own audit feeds the workspace projection and the ops view.
    // A failed read is `None`; the projection says the audit could not be read.
    let (audit, audit_truncated) =
        match read_audit_tail(&app.data.join("events.jsonl"), panel::TIMELINE_LINES) {
            Ok(tail) => (Some(tail.lines), tail.truncated),
            Err(_) => (None, false),
        };
    let rendered_at_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0);

    let txns = txn_facts(app, audit.as_deref(), rendered_at_ms);
    let sessions = session_facts(app, audit.as_deref(), &txns);
    panel::PanelFacts {
        version: app.release.version.clone(),
        channel: app.release.channel.clone(),
        audit,
        audit_truncated,
        // Retired: 2.2.0 ignores a legacy deployment link's `url`, so this is `None` and the
        // panel's "linked" fact is absent on every upgraded or fresh device.
        hub_origin: app.hub_origin.clone(),
        sessions,
        txns,
    }
}
