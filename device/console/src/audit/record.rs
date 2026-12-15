//! The audit record's write side: the line shape, the retention budget and the
//! append/publish/cursor doors, split out of the parent module.
//!
//! The parent keeps the [`Audit`] assembly (the file, the live streams and the
//! ownership map), the Ops replay seam and the window/day query readout. This
//! module is where a line is born and where the buffered reconnect reads happen;
//! the file itself stays `JsonLines`' budget in the parent's constructor.

use serde::Serialize;
use serde_json::{json, Value};

use super::{Audit, AuditDenied, DEVICE_EVENT_REPLAY_CAPACITY};
use crate::workspace::{WorkspaceId, WS_AUDIT_DENIED};

/// The audit record's retention budget: the rows' JSON bytes.
pub(crate) const AUDIT_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// Who made a call the console proxied.
///
/// The route is the fact: `/mcp` is the operator's own page on the operator session, and
/// `/terminal/:device/:session/stream` reads for that page; `/mcp/:id` and `/mcp/all` are an AI
/// client that presented a grant or a token. It is deliberately not derived from `token_id`: a grant
/// on the standard route is a client with no token record, and the operator's `/mcp` carries none
/// either, so the token id alone cannot tell the two audiences apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Caller {
    /// The console itself: the operator page's `/mcp` calls, and the terminal stream's reads.
    Console,
    /// An AI client holding a grant or a permanent token.
    Client,
}

/// One audit line.
///
/// The absence of a body field is the design: the struct cannot carry one even by accident.
#[derive(Serialize)]
pub(crate) struct Entry<'a> {
    /// The console's clock when the action finished, in Unix milliseconds.
    pub(crate) ts_ms: u64,
    /// `enroll`, `register`, `grant`, `token`, `token_revoke`, `auth`, `mcp`, `device`, `poll`
    /// or `denied`. A `poll` line is a failed console poll; a successful one is not written.
    pub(crate) kind: &'static str,
    /// The device the action names, in canonical lowercase hex, when it names one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) device_id: Option<&'a str>,
    /// The console's outcome code: the status a refusal produced, `200` for an answer, or `424`
    /// for a tool-level failure that MCP carried inside a 200 result.
    pub(crate) status: u16,
    /// Why, for a refusal, a device error or a tool-level failure: a short reason, never a body.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) detail: Option<&'a str>,
    /// The tool a `tools/call` named, or the boundary a `device` line names (`device.left` /
    /// `device.joined`). The name is an authorization fact; the arguments are a body.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) tool: Option<&'a str>,
    /// The transaction the call rode, when the console attached one. It is the row field the page
    /// groups by, and it joins this line to the device's own `txn.begin`/`call.*` rows. Absent on an
    /// exempt tool, on a client token's call the console only forwarded, and on an older device that
    /// records no transactions — the page reads both as "not recorded", never as a transaction.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) txn: Option<&'a str>,
    /// The permanent token record that authenticated this call, by id — never the secret.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) token_id: Option<&'a str>,
    /// The audience of a proxied call, or `console` on a channel boundary. Absent on operator
    /// actions and on lines older than the field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) caller: Option<Caller>,
    /// The machine journal's `seq` for this call's outcome half, when the device named one.
    ///
    /// §4.2's other half: the trace joins the two records, and this is *where* in the machine's
    /// journal the joined call sits. Absent on operator actions, on exchanges that never reached the
    /// machine, and on lines written before the field existed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) machine_seq: Option<u64>,
    /// The `trace.call` of the proxied exchange this line records, when it records one.
    ///
    /// §4.2's join: the device journal's `call.started` and `call.finished|denied` carry the same
    /// value, so a reader pairs the two records on it instead of comparing two clocks. A line that
    /// proxied nothing — a grant, a token, a sign-in, a channel boundary — has none, and neither
    /// does a line written before this field existed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) trace: Option<&'a str>,
    /// The authenticated principal the console derived for this action, when it derived one:
    /// `session`, `access:<email>` or `proxy:<login>`.
    ///
    /// This is attribution from the verified credential, never from a request header or body: a
    /// caller that names itself in `trace`, a viewer header or a payload cannot write itself here.
    /// Absent on lines older than the field and on lines with no principal to name (the console's
    /// own polls, a device's channel boundary, an unauthenticated refusal in the denial log).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) actor: Option<&'a str>,
}

impl Audit {
    /// Append one line.
    ///
    /// The live stream is published by the caller, not here: the sentence a person reads needs the
    /// call's arguments, which this file must never hold. [`Audit::publish`] is the one door.
    pub(crate) async fn append(&self, entry: &Entry<'_>) -> bool {
        self.file.append(entry).await
    }

    /// Publish one live event (already humanised) to every open `/events`. No subscriber is fine: the
    /// stream is for whoever is watching, and nobody watching is not an error.
    ///
    /// A relayed device event is also remembered for the page's `Last-Event-ID` reconnect: the
    /// broadcast is not replayable, and the reconnect buffer is the page's history where the
    /// snapshot is not. Activity lines and a call's `started`/`finished` frames are broadcast only.
    pub(crate) fn publish(&self, value: Value) {
        if value.get("device_event").is_some() {
            let mut events = self
                .recent_device_events
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if events.len() == DEVICE_EVENT_REPLAY_CAPACITY {
                events.pop_front();
            }
            events.push_back(value.clone());
        }
        let _ = self.live.send(value);
    }

    /// Publish the invalidation of the fleet the page holds: a channel boundary or a fleet write
    /// (a registration, a rename, a removal) changed what `/fleet` answers.
    ///
    /// The payload is the fact, never the rows: `/fleet` stays the one shape of the list, and the
    /// page rereads it instead of being handed a second definition. It rides the same lossy
    /// broadcast as every live event, which is enough: a reconnect already rereads, and this only
    /// shrinks the window between two reads.
    pub(crate) fn publish_fleet_changed(&self) {
        self.publish(json!({ "fleet": true }));
    }

    /// Publish the invalidation of the token names the page holds: a token was minted, rotated or
    /// revoked.
    pub(crate) fn publish_tokens_changed(&self) {
        self.publish(json!({ "token": true }));
    }

    /// Record which workspace owns a device's journal before any cursor is served.
    ///
    /// Task 8 calls this with the owner resolved from `DeviceRegistry::get_for`; until then a
    /// device with no recorded owner is adopted into the caller's workspace on its first read.
    /// Shared by every clone, like the replay buffer and the live stream.
    // Task 8 wires the only production caller; until then the ownership tests exercise it.
    pub(crate) fn admit_for(&self, device: &str, workspace: &WorkspaceId) {
        self.owners
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(device.to_owned(), *workspace);
    }

    /// The local workspace's buffered device events after `seq`, oldest first.
    ///
    /// The legacy cursor supplies this store's own namespace. It cannot be denied by construction:
    /// events published here are local and legacy devices are adopted into the local workspace.
    #[allow(dead_code)] // legacy local-namespace cursor wrapper
    pub(crate) fn events_after(&self, device: &str, seq: u64) -> Vec<Value> {
        self.events_after_for(device, seq, &self.local)
            .unwrap_or_default()
    }

    /// The buffered device events for one device after `seq`, oldest first, for `workspace`.
    ///
    /// A page that reconnects with `Last-Event-ID: device:<device>:<seq>` gets these before the live
    /// stream. Past the buffer the answer is a snapshot: S1 does not re-open the device journal.
    /// The ownership check precedes the read, so a foreign cursor returns only the denial code and
    /// no event bytes — no owner id and no body reaches the caller, an error or a log.
    pub(crate) fn events_after_for(
        &self,
        device: &str,
        seq: u64,
        workspace: &WorkspaceId,
    ) -> Result<Vec<Value>, AuditDenied> {
        {
            let mut owners = self
                .owners
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(owner) = owners.get(device) {
                if *owner != *workspace {
                    return Err(AuditDenied::WorkspaceDenied(WS_AUDIT_DENIED));
                }
            } else {
                owners.insert(device.to_owned(), *workspace);
            }
        }
        let events = self
            .recent_device_events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(events
            .iter()
            .filter(|value| {
                let event = &value["device_event"];
                event["device"].as_str() == Some(device)
                    && event["event"]["seq"].as_u64().is_some_and(|row| row > seq)
            })
            .cloned()
            .collect())
    }

    /// The newest `limit` lines for a caller that cannot await.
    ///
    /// The page role's snapshot seam retired with C5c-3; the scan is [`Audit::newest`]'s — the
    /// retained record, newest first — and only the read itself blocks.
    #[allow(dead_code)] // the page-host snapshot seam retired with C5c-3; the record tests still drive it
    pub(crate) fn newest_blocking(&self, limit: usize) -> Vec<Value> {
        self.file.newest_blocking(limit)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::{Audit, AuditDenied};
    use super::*;

    const DEVICE: &str = "abababababababababababababababababababababababababababababababab";

    /// A directory this test owns, removed with it.
    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "summrise-audit-unit-{}-{label}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("the test directory is creatable");
            TempDir(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Write lines oldest first, as the writer appends them.
    fn write_audit(dir: &Path, lines: &[Value]) {
        let record = summrise_record::Record::open_file(dir.join("audit.db"), u64::MAX)
            .expect("the audit record opens");
        for line in lines {
            let ts_ms = line["ts_ms"].as_u64().unwrap_or(0) as i64;
            record
                .append(ts_ms, line.to_string())
                .expect("the line is recorded");
        }
    }

    #[tokio::test]
    async fn an_old_jsonl_index_is_imported_once() {
        let dir = TempDir::new("audit-import");
        std::fs::write(
            dir.0.join("audit.1.jsonl"),
            format!(
                "{}\n",
                serde_json::json!({ "ts_ms": 1, "kind": "register" })
            ),
        )
        .expect("the old generation writes");
        std::fs::write(
            dir.0.join("audit.jsonl"),
            format!("{}\n", serde_json::json!({ "ts_ms": 2, "kind": "auth" })),
        )
        .expect("the old file writes");

        let audit = Audit::new(&dir.0, u64::MAX);
        let lines = audit.newest(10).await;
        assert_eq!(lines.len(), 2, "both old lines were imported: {lines:?}");
        assert_eq!(lines[0]["kind"], serde_json::json!("auth"));
        assert_eq!(lines[1]["kind"], serde_json::json!("register"));
        assert_eq!(audit.source().await.file.as_deref(), Some("audit.db"));

        let again = Audit::new(&dir.0, u64::MAX);
        assert_eq!(
            again.newest(10).await.len(),
            2,
            "a second open does not import again"
        );
    }

    /// A proxied call's line names the `trace.call` that joins it to the device journal's pair; an
    /// operator action proxied nothing, so its line has no trace at all — not a null one.
    #[tokio::test]
    async fn a_proxied_call_line_carries_its_trace_and_an_operator_action_has_none() {
        let dir = TempDir::new("trace-join");
        let audit = Audit::new(&dir.0, AUDIT_MAX_BYTES);
        for (kind, tool, trace) in [
            ("mcp", Some("host.facts"), Some("console-abc-1")),
            ("grant", None, None),
        ] {
            assert!(
                audit
                    .append(&Entry {
                        ts_ms: 7,
                        kind,
                        device_id: None,
                        status: 200,
                        detail: None,
                        tool,
                        token_id: None,
                        caller: None,
                        trace,
                        txn: None,
                        machine_seq: None,
                        actor: None,
                    })
                    .await
            );
        }
        let lines = audit.newest(2).await;
        assert_eq!(lines[1]["trace"], serde_json::json!("console-abc-1"));
        assert!(
            lines[0].get("trace").is_none(),
            "an operator action writes no trace field: {}",
            lines[0]
        );
    }

    /// The page's snapshot seam is synchronous; its read must agree with `/audit`'s about the
    /// index.
    #[tokio::test]
    async fn the_blocking_snapshot_read_matches_the_async_read() {
        let dir = TempDir::new("snapshot-blocking");
        write_audit(
            &dir.0,
            &[
                serde_json::json!({ "ts_ms": 3, "kind": "grant" }),
                serde_json::json!({ "ts_ms": 4, "kind": "grant" }),
            ],
        );
        let audit = Audit::new(&dir.0, AUDIT_MAX_BYTES);
        write_audit(
            &dir.0,
            &[serde_json::json!({ "ts_ms": 1, "kind": "register" })],
        );

        for limit in [0usize, 1, 2, 3, 10] {
            assert_eq!(
                audit.newest(limit).await,
                audit.newest_blocking(limit),
                "limit {limit}"
            );
        }
    }

    /// The page keeps the newest device events so a reconnect can be handed what it missed.
    #[test]
    fn buffered_device_events_replay_after_a_cursor() {
        let dir = TempDir::new("replay");
        let audit = Audit::new(&dir.0, AUDIT_MAX_BYTES);
        for (device, seq) in [("a", 1u64), ("a", 2), ("b", 1)] {
            audit.publish(serde_json::json!({
                "device_event": { "device": device, "event": { "seq": seq } }
            }));
        }
        let replayed = audit.events_after("a", 1);
        assert_eq!(replayed.len(), 1);
        assert_eq!(replayed[0]["device_event"]["event"]["seq"], 2);
        assert!(audit.events_after("a", 2).is_empty());
        assert_eq!(audit.events_after("b", 0).len(), 1);

        // A clone is the same index: the page and the console's control role share one stream.
        let other = audit.clone();
        assert_eq!(other.events_after("b", 0).len(), 1);
    }

    #[test]
    fn an_audit_cursor_is_served_only_to_the_device_owner() {
        use crate::workspace::{Workspace, WS_AUDIT_DENIED};
        let a = Workspace::fixture(1);
        let b = Workspace::fixture(2);
        let dir = TempDir::new("owner");
        let audit = Audit::new(&dir.0, AUDIT_MAX_BYTES);
        audit.admit_for(DEVICE, &a.id);
        audit.publish(serde_json::json!({
            "device_event": { "device": DEVICE, "event": { "seq": 1 } }
        }));

        // B gets only the denial code: no event bytes cross the workspace boundary.
        assert_eq!(
            audit.events_after_for(DEVICE, 0, &b.id),
            Err(AuditDenied::WorkspaceDenied(WS_AUDIT_DENIED))
        );
        assert_eq!(audit.events_after_for(DEVICE, 0, &a.id).unwrap().len(), 1);
        // The legacy local cursor cannot reach a device admitted to another workspace: it fails
        // closed rather than serving A's events to a caller whose namespace does not own them.
        // The unchanged `buffered_device_events_replay_after_a_cursor` test pins the legacy path.
        assert!(audit.events_after(DEVICE, 0).is_empty());

        // A device with no recorded owner is adopted into the caller's workspace once, rather
        // than silently hidden from every caller (the in-memory form of the load-time rule).
        let unowned = TempDir::new("unowned");
        let other = Audit::new(&unowned.0, AUDIT_MAX_BYTES);
        other.publish(serde_json::json!({
            "device_event": { "device": DEVICE, "event": { "seq": 3 } }
        }));
        let adopted = other
            .events_after_for(DEVICE, 0, &b.id)
            .expect("legacy adoption");
        assert_eq!(adopted.len(), 1);
        assert_eq!(
            other.events_after_for(DEVICE, 0, &a.id),
            Err(AuditDenied::WorkspaceDenied(WS_AUDIT_DENIED)),
            "once adopted into B, A cannot read it"
        );
    }
}
