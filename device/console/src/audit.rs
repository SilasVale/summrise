//! The console's operator-action index at `<data>/audit.db`.
//!
//! One line per **authenticated** action: `{"ts_ms","kind","device_id?","status","detail?","tool?","token_id?","caller?","actor?"}`.
//! The surviving console producers are sign-in/join (`auth`), test-seeded operator actions
//! (`register`, `enroll`, `grant`, `token`), a channel boundary (`device`), and authenticated
//! refusals (`denied`); the entry stream carrier writes its per-request `entry_route` row through
//! the same record. The MCP proxy, terminal stream and poller that once wrote `mcp`/`poll` rows
//! retired with S5 P2/P3, and the J read routes that read the record retired in T4b — the hub entry
//! keeps its own audit index at `<hub data>/audit.db` (S4b) and reads it in-process.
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

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex};

use serde_json::Value;

use crate::jsonl::JsonLines;
use crate::workspace::WorkspaceId;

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
    live: tokio::sync::broadcast::Sender<Value>,
    /// The newest relayed device events, so a page that reconnects with a `Last-Event-ID` can be
    /// handed what it missed instead of only a snapshot. Bounded: a device event older than this is
    /// still in the device's journal, but the console does not ask for it during S1.
    ///
    /// It lives here because device events already travel through [`Audit::publish`]: the page's
    /// reconnect buffer is a property of the stream the page follows, not of the channel registry.
    /// Shared by every clone, like the broadcast.
    recent_device_events: std::sync::Arc<Mutex<VecDeque<Value>>>,
    /// Which workspace owns each device's journal. A cursor is served only to that workspace.
    /// Owners are in-process facts, never written into an audit line or an error.
    owners: Arc<Mutex<HashMap<String, WorkspaceId>>>,
    /// This store's pre-Task-8 namespace: an in-memory sentinel, not the persisted
    /// `workspace.json` identity. The legacy cursor uses it so its path is unchanged until
    /// Task 8 serves foreign callers through `events_after_for`.
    #[allow(dead_code)] // legacy local-namespace cursor wrapper
    local: WorkspaceId,
}

/// How many appended lines the live stream may carry before a slow subscriber is told it lagged.
pub(crate) const LIVE_AUDIT_CAPACITY: usize = 256;

/// How many relayed device events the page's reconnect buffer keeps.
pub(crate) const DEVICE_EVENT_REPLAY_CAPACITY: usize = 512;

/// Why a device journal cursor was refused before any buffered event was read.
///
/// `Copy + Eq` so Task 8 can match it in a handler and map the single arm to `WS_AUDIT_DENIED`.
/// The code is a wire constant; no owner id or event body is carried.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum AuditDenied {
    /// The calling workspace does not own the device whose journal is being replayed.
    WorkspaceDenied(&'static str),
}

mod record;

pub(crate) use record::{Caller, Entry, AUDIT_MAX_BYTES};

mod window;

pub(crate) use window::{parse_channel_gap_ms, DeviceGapClaim, DEVICE_JOINED, DEVICE_LEFT};

impl Audit {
    /// The audit file under `data`, capped at `max_bytes`.
    pub(crate) fn new(data: &Path, max_bytes: u64) -> Audit {
        let (live, _) = tokio::sync::broadcast::channel(LIVE_AUDIT_CAPACITY);
        Audit {
            file: std::sync::Arc::new(JsonLines::new(data.join(AUDIT_FILE), max_bytes)),
            live,
            recent_device_events: std::sync::Arc::new(Mutex::new(VecDeque::new())),
            owners: Arc::new(Mutex::new(HashMap::new())),
            local: WorkspaceId::mint(),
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
