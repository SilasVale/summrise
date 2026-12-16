//! The audit record's write side: the line shape, the retention budget and the
//! append/publish/cursor doors, split out of the parent module.
//!
//! The parent keeps the [`Audit`] assembly (the file, the live streams and the
//! ownership map). This module is where a line is born and where the buffered
//! reconnect reads happen; the file itself stays `JsonLines`' budget in the
//! parent's constructor.

use serde::Serialize;
use serde_json::{json, Value};

use super::Audit;

/// The audit record's retention budget: the rows' JSON bytes.
pub(crate) const AUDIT_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// Who made a call the console proxied.
///
/// The route was the fact while the MCP proxy and terminal stream lived (S5 P2/P3 retired them):
/// the operator's own routes wrote `Console`, an AI client holding a grant or token wrote `Client`.
/// A channel boundary still writes `Console`; it is deliberately not derived from `token_id`.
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
    /// `session` or `entry`.
    ///
    /// This is attribution from the verified credential, never from a request header or body: a
    /// caller that names itself in `trace` or a payload cannot write itself here.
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
    /// stream is for whoever is watching, and nobody watching is not an error. The page follows the
    /// hub entry's `/events` since C5c-3, so this broadcast has no console subscriber; it keeps the
    /// writer path one shape.
    pub(crate) fn publish(&self, value: Value) {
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
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::Audit;
    use super::*;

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

    /// The record's lines, newest first, read straight from `audit.db` through the record's own
    /// API: the J read routes that used to expose them retired in T4b.
    fn read_audit(dir: &Path) -> Vec<Value> {
        let record = summrise_record::Record::open_file(dir.join("audit.db"), u64::MAX)
            .expect("the audit record opens");
        let mut lines: Vec<Value> = record
            .read_from(0)
            .expect("the audit record reads")
            .iter()
            .map(|row| serde_json::from_str(&row.json).expect("a row is JSON"))
            .collect();
        lines.reverse();
        lines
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

        let _audit = Audit::new(&dir.0, u64::MAX);
        let lines = read_audit(&dir.0);
        assert_eq!(lines.len(), 2, "both old lines were imported: {lines:?}");
        assert_eq!(lines[0]["kind"], serde_json::json!("auth"));
        assert_eq!(lines[1]["kind"], serde_json::json!("register"));
        assert!(dir.0.join("audit.db").exists(), "the record takes the name");

        let _again = Audit::new(&dir.0, u64::MAX);
        assert_eq!(
            read_audit(&dir.0).len(),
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
        let lines = read_audit(&dir.0);
        assert_eq!(lines[1]["trace"], serde_json::json!("console-abc-1"));
        assert!(
            lines[0].get("trace").is_none(),
            "an operator action writes no trace field: {}",
            lines[0]
        );
    }
}
