//! The control role's audit seam: the write-side row shape the console wrote and the
//! trait the hub audit index implements (S4b).
//!
//! Rows are row-for-row the console's `audit::Entry` shape: `ts_ms`, `kind`, an optional
//! `device_id`, the outcome `status`, optional `detail`/`tool`/`txn`/`token_id`, the
//! `caller` audience, `machine_seq`, `trace` and the verified `actor`. No request body is
//! ever a field. `ControlAudit` is the one sink; the default is a no-op, the hub audit
//! index (S4b) implements it, and tests record rows in memory.

use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;

use serde::Serialize;
use serde_json::Value;

/// Who made a call: the operator's own page or an AI client.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Caller {
    /// The console/hub itself.
    Console,
    /// An AI client holding a grant or a permanent token.
    Client,
}

/// One audit line, the console's stored shape.
#[derive(Clone, Debug, Serialize)]
pub struct Entry<'a> {
    /// Unix milliseconds when the action finished.
    pub ts_ms: u64,
    /// `enroll`, `register`, `grant`, `token`, `token_revoke`, `auth`, `workspace.policy`,
    /// `member.*`, `denied`, `mcp`, ...
    pub kind: &'static str,
    /// The device the action names, when it names one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_id: Option<&'a str>,
    /// The outcome code.
    pub status: u16,
    /// Why, for a refusal or a bounded fact.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<&'a str>,
    /// The tool or boundary an action names, never its arguments.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool: Option<&'a str>,
    /// The transaction when one is attached.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub txn: Option<&'a str>,
    /// The permanent-token record id, never its secret.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_id: Option<&'a str>,
    /// The audience of a proxied call.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caller: Option<Caller>,
    /// The machine journal sequence of a call's outcome half.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub machine_seq: Option<u64>,
    /// The `trace.call` joining a call's two records.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trace: Option<&'a str>,
    /// The verified principal's bounded label.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actor: Option<&'a str>,
}

/// The one audit sink: append one row and (optionally) publish a change fact.
pub trait ControlAudit: Send + Sync {
    /// Append one row. Errors are the sink's to log; the caller never fails an action on audit.
    fn append<'a>(&'a self, entry: &'a Entry<'_>) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

    /// The fleet rows changed (registration, rename, removal).
    fn fleet_changed(&self) {}
    /// A token was minted, rotated or revoked.
    fn tokens_changed(&self) {}
    /// Enrollment codes changed.
    fn enrollment_changed(&self) {}
}

/// The default sink: rows are dropped, no fact is published.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoAudit;

impl ControlAudit for NoAudit {
    fn append<'a>(
        &'a self,
        _entry: &'a Entry<'_>,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async {})
    }
}

/// An in-memory recorder: the unit-test sink and the room-for-everything `Audit` the
/// moved store tests construct as `Audit::new(&data, max_bytes)`.
#[derive(Default)]
pub struct Audit {
    rows: Mutex<Vec<Value>>,
    events: Mutex<Vec<&'static str>>,
}

impl Audit {
    /// Construct a recorder. The path and budget are accepted for the console's call shape.
    pub fn new(_data: &std::path::Path, _max_bytes: u64) -> Audit {
        Audit::default()
    }

    /// Append one row, awaiting the same contract the production sink offers.
    pub async fn append(&self, entry: &Entry<'_>) {
        ControlAudit::append(self, entry).await
    }

    /// The newest `limit` rows, oldest first (the console `Audit::newest` shape).
    pub async fn newest(&self, limit: usize) -> Vec<Value> {
        let rows = self.rows.lock().unwrap_or_else(|p| p.into_inner());
        let start = rows.len().saturating_sub(limit);
        let mut newest = rows[start..].to_vec();
        newest.reverse();
        newest
    }

    /// Rows recorded, for assertions.
    pub fn len(&self) -> usize {
        self.rows.lock().unwrap_or_else(|p| p.into_inner()).len()
    }

    /// Whether no row was recorded.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Recorded change facts, in order.
    pub fn events(&self) -> Vec<&'static str> {
        self.events
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

impl ControlAudit for Audit {
    fn append<'a>(&'a self, entry: &'a Entry<'_>) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            let value = serde_json::to_value(entry).expect("audit row serializes");
            self.rows
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(value);
        })
    }

    fn fleet_changed(&self) {
        self.events
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push("fleet");
    }

    fn tokens_changed(&self) {
        self.events
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push("token");
    }

    fn enrollment_changed(&self) {
        self.events
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push("enroll");
    }
}
