//! The console's operator-action index at `<data>/audit.db`.
//!
//! One line per **authenticated** action: `{"ts_ms","kind","device_id?","status","detail?","tool?","token_id?","caller?","actor?"}`.
//! The surviving console producers are test-seeded operator actions (`register`), and
//! authenticated refusals (`denied`). The sign-in/join rows retired in C5c-5, the channel boundary
//! (`device`) with the channel stack in S5 P4, the entry stream carrier with the device link in
//! S5 P4, the MCP proxy/terminal stream/poller in S5 P2/P3, and the J read routes in T4b — the hub
//! entry keeps its own audit index at `<hub data>/audit.db` (S4b) and reads it in-process. The
//! ownership/replay helpers that served the `/events` stream retired with the page origin (C5c-3).
//! `status` is the console's outcome code: the HTTP status a refusal produced, or `200` for an
//! answer that crossed as a success. `detail` is a short reason: the console's wire error code for
//! a refusal or a bounded reason for a `device` boundary. `tool` names the boundary on a `device`
//! line (`device.joined` / `device.left`); the arguments are the operator's data and never reach
//! this file. `token_id` is a permanent token *record's* id, never the `srm_` secret.
//!
//! `caller` is the **audience** of a proxied call, and it is not `token_id`. A channel boundary
//! writes `console`: it is a fact the console observed, and it must never be counted as a client's
//! call.
//!
//! A request that fails authentication never reaches this file. Those refusals are an
//! unauthenticated caller's to generate at will, so they live in [`crate::denials`], rate-limited
//! and capped on their own; an unauthenticated flood therefore cannot prune the audit history
//! away. Registration is the one proof outside an operator session: a registration that passes its
//! code and signature is an authenticated action, and a failed one is a denial.
//!
//! **No payload body is ever written.** The index records that an action happened and whether it
//! succeeded, never what it contained.
//!
//! The record is capped at [`AUDIT_MAX_BYTES`]: retention prunes the oldest rows, so a flood
//! shortens the history but never splits it across files a reader has to stitch together. The
//! discipline is [`JsonLines`]'s.

use std::path::Path;

use serde_json::Value;

use crate::jsonl::JsonLines;

/// The old file name; the record is its `audit.db` sibling, imported once.
const AUDIT_FILE: &str = "audit.jsonl";

/// The append-only audit index; the denial log reuses [`Entry`] as its line shape.
///
/// Cheap to clone: the console's `Inner` and the channel registry hold the same file and the same
/// live stream, so a channel boundary is appended by the process that saw it, not queued through a
/// second writer.
#[derive(Clone)]
pub(crate) struct Audit {
    file: std::sync::Arc<JsonLines>,
    /// Every line as it is appended, for the live activity stream.
    ///
    /// A broadcast and not a queue: a page that falls behind is told it lagged and asks for the file's
    /// newest lines again, instead of the console holding a per-subscriber backlog nobody bounded.
    /// The page follows the hub entry's `/events` since C5c-3; the console's own broadcast keeps the
    /// writer path one shape and publishes to no subscriber.
    live: tokio::sync::broadcast::Sender<Value>,
}

/// How many appended lines the live stream may carry before a slow subscriber is told it lagged.
pub(crate) const LIVE_AUDIT_CAPACITY: usize = 256;

mod record;

pub(crate) use record::{Caller, Entry, AUDIT_MAX_BYTES};

mod window;

pub(crate) use window::{DEVICE_JOINED, DEVICE_LEFT};

impl Audit {
    /// The audit file under `data`, capped at `max_bytes`.
    pub(crate) fn new(data: &Path, max_bytes: u64) -> Audit {
        let (live, _) = tokio::sync::broadcast::channel(LIVE_AUDIT_CAPACITY);
        Audit {
            file: std::sync::Arc::new(JsonLines::new(data.join(AUDIT_FILE), max_bytes)),
            live,
        }
    }
}

/// The temporary adapter that lets the moved control stores (workspace writes, handlers still
/// in the console during C1/C2) write their console rows through the shared control audit seam.
/// The console audit index stays the writer until C5d; S4b implements the same trait for the hub
/// audit index.
impl summrise_control::audit::ControlAudit for Audit {
    fn append<'a>(
        &'a self,
        row: &'a summrise_control::audit::Entry<'_>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            let entry = Entry {
                ts_ms: row.ts_ms,
                kind: row.kind,
                device_id: row.device_id,
                status: row.status,
                detail: row.detail,
                tool: row.tool,
                txn: row.txn,
                token_id: row.token_id,
                caller: row.caller.map(|caller| match caller {
                    summrise_control::audit::Caller::Console => Caller::Console,
                    summrise_control::audit::Caller::Client => Caller::Client,
                }),
                machine_seq: row.machine_seq,
                trace: row.trace,
                actor: row.actor,
            };
            let _ = Audit::append(self, &entry).await;
        })
    }

    fn fleet_changed(&self) {
        Audit::publish_fleet_changed(self);
    }

    fn tokens_changed(&self) {
        Audit::publish_tokens_changed(self);
    }
}
