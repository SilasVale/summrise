//! Operator audit rows and journal events.
//!
//! Every operator transition is one closed-set row in `events.jsonl` (the same append lock and
//! rotation as every call pair) plus one journal event of the same name on the control plane, so
//! the page's single `/events` SSE channel pushes it live. Rows carry ids, closed kinds and clock
//! values only: never an argument payload, a secret or a pixel.

use std::sync::Arc;

use serde_json::{json, Value};

use crate::mcp::Audit;

/// One audited operator fact: the event name, the closed payload and the journal attribution.
#[derive(Clone, Debug)]
pub(crate) struct EmittedRow {
    pub(crate) event: &'static str,
    pub(crate) scope: &'static str,
    pub(crate) device_id: String,
    pub(crate) payload: Value,
    pub(crate) trace: Option<String>,
    pub(crate) subject: Option<Value>,
    /// Actor named as `by` in `events.jsonl`; `None` is the operator's own row ("operator").
    pub(crate) by: Option<String>,
}

impl EmittedRow {
    pub(crate) fn new(
        event: &'static str,
        scope: &'static str,
        device_id: &str,
        payload: Value,
    ) -> Self {
        Self {
            event,
            scope,
            device_id: device_id.to_owned(),
            payload,
            trace: None,
            subject: Some(json!({ "door": "panel" })),
            by: None,
        }
    }

    pub(crate) fn with_trace(mut self, trace: Option<&str>) -> Self {
        self.trace = trace.map(str::to_owned);
        self
    }

    /// Attribute the row to the holder/caller that caused it (and its door subject) instead of
    /// the operator default. Used by `task.detached`: the AI connection went away, not the page.
    pub(crate) fn with_actor(mut self, by: &str, subject: Value) -> Self {
        self.by = Some(by.to_owned());
        self.subject = Some(subject);
        self
    }

    /// The `events.jsonl` row: `v`, closed event name, clock, scope, device and actor beside the
    /// event's own fields.
    pub(crate) fn audit_json(&self, ts_ms: i64) -> Value {
        let mut row = self.payload.clone();
        if let Some(object) = row.as_object_mut() {
            object.insert("v".to_owned(), json!(1));
            object.insert("event".to_owned(), json!(self.event));
            object.insert("ts_ms".to_owned(), json!(ts_ms));
            object.insert("scope".to_owned(), json!(self.scope));
            object.insert("device_id".to_owned(), json!(self.device_id));
            object.insert(
                "by".to_owned(),
                json!(self.by.as_deref().unwrap_or("operator")),
            );
        }
        row
    }
}

/// Publish one operator event on the process journal, returning its sequence when one is open.
pub(crate) fn publish(
    bus: Option<&summrise_bus::Bus>,
    event: &str,
    subject: Option<Value>,
    trace: Option<&str>,
    payload: Value,
) -> Option<u64> {
    let bus = bus?;
    let envelope = bus
        .publish_traced(summrise_bus::Plane::Control, event, subject, trace, payload)
        .ok()?;
    Some(envelope.seq)
}

/// Append the audit row and, only when that row is durable, publish the matching journal event.
/// Answers whether the audit row was written; callers that must not change state or answer a
/// decision on an unwritable log refuse when this is `false`.
pub(crate) async fn emit(
    audit: &Audit,
    bus: Option<&summrise_bus::Bus>,
    row: EmittedRow,
    now_ms: i64,
) -> bool {
    if !audit.record_operator_row(&row.audit_json(now_ms)).await {
        return false;
    }
    let _ = publish(
        bus,
        row.event,
        row.subject,
        row.trace.as_deref(),
        row.payload,
    );
    true
}

/// Append one operator audit row without publishing a journal event (handover rows are written
/// before the state changes; their events publish after the transfer commits).
pub(crate) async fn write_audit_only(audit: &Audit, row: &EmittedRow, now_ms: i64) -> bool {
    audit.record_operator_row(&row.audit_json(now_ms)).await
}

/// Publish one already-audited operator event on the process journal.
pub(crate) fn publish_event(bus: Option<&summrise_bus::Bus>, row: &EmittedRow) -> Option<u64> {
    publish(
        bus,
        row.event,
        row.subject.clone(),
        row.trace.as_deref(),
        row.payload.clone(),
    )
}

/// Emit rows from a synchronous context (a dropped page connection): spawn the audit/journal
/// writes when a runtime is current, and drop them during shutdown (nothing is listening then).
pub(crate) fn spawn_emit(
    audit: Arc<Audit>,
    bus: Option<Arc<summrise_bus::Bus>>,
    rows: Vec<EmittedRow>,
    now_ms: i64,
) {
    if rows.is_empty() {
        return;
    }
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn(async move {
            for row in rows {
                let _ = emit(audit.as_ref(), bus.as_deref(), row, now_ms).await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_audit_row_is_closed_shape_with_the_operator_actor() {
        let row = EmittedRow::new(
            "operator.paused",
            "local",
            "dev-1",
            json!({ "scope": "all", "operator_paused": true, "paused": true, "revision": 3 }),
        )
        .with_trace(Some("call-9"));
        let json = row.audit_json(1_700);
        assert_eq!(json["v"], 1);
        assert_eq!(json["event"], "operator.paused");
        assert_eq!(json["ts_ms"], 1_700);
        assert_eq!(json["scope"], "local");
        assert_eq!(json["device_id"], "dev-1");
        assert_eq!(json["by"], "operator");
        assert_eq!(json["operator_paused"], true);
        assert_eq!(row.trace.as_deref(), Some("call-9"));
        assert_eq!(row.subject.as_ref().unwrap()["door"], "panel");
    }
}
