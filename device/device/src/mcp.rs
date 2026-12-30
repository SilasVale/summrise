//! The MCP surface (design §4.5): the capability registry, spoken over streamable HTTP.
//!
//! The endpoint is mounted at `/mcp` behind the install token (the same `Authorization: Bearer`
//! check as `/api/state`), and it has no tool list of its own: `tools/list` is a reading of
//! `summrise_core::registry::CAPABILITIES`, so a tool that no capability declares is not advertised.
//!
//! Every `tools/call` walks the same path the HTTP authorization endpoint walks: resolve the tool in
//! the registry (absent → deny), build the device's `Ctx` (`Owner`, because the install token was
//! presented), ask `authorize`, and only then call the capability. The audit writes a `begin` line
//! (`{id, ts_ms, event, tool, decision}`) **before** dispatch and an `end` line (`{id, ts_ms, event,
//! ok, error_kind}`) after it: a session close or a crash between them leaves the begin line, which
//! is the honest record of a side effect that may have happened. The tool name is recorded (cut to
//! a bounded length); no argument value is ever logged.
//!
//! The request body is bounded before rmcp parses it: [`MAX_BODY_BYTES`] is checked from
//! `Content-Length` and enforced while collecting the body, so an oversized request is 413 rather
//! than an allocation. The per-tool caps (1 MiB file, 1 MiB serialized memory entry) then apply to a
//! payload the process has already agreed to hold.

use std::path::PathBuf;
use std::sync::Arc;

use crate::capabilities::{browser, forward, loops, memory, monitor, records, runs, terminal};
use crate::config::{Config, Release};
use crate::files_baseline::Baselines;
use crate::plugins::host::PluginHost;
use crate::restart;
use crate::store::Store;
use crate::txns::TxnRegistry;
use rmcp::model::CallToolResult;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use serde_json::{Map, Value};
use summrise_core::grant::Grant as ConsoleGrant;
#[cfg(test)]
use summrise_core::WORKING_TXN_ARG;
use summrise_core::{Holder, HolderKind, RowKind, SessionRef, Transport, TxnId, TxnPolicy};

mod action_card;
mod audit;
mod audit_summary;
mod body_limit;
mod builders;
mod call;
mod call_args;
mod call_failure;
mod call_meta;
mod client_hint;
mod contract;
mod dispatch;
mod door;
mod finish;
mod invoke;
mod loop_runner;
mod media;
mod operator;
mod operator_clear;
mod operator_stop;
mod operator_surface;
mod refusal;
mod registry;
mod server;
mod service;
mod session;
mod session_watch;
mod task_lifecycle;
mod txn_lifecycle;

pub(crate) use action_card::RecentCalls;
pub(crate) use audit::{publish_task_event, record_task_expiry, Audit, AuditIdentity};
use audit_summary::audit_tool;
#[cfg(test)]
use audit_summary::forward_list_keys;
pub(crate) use audit_summary::{end_line_facts, summarize_args};
pub(crate) use body_limit::{limit_request_body, MAX_BODY_BYTES};
pub(crate) use call_failure::CallFailure;
use call_failure::{jsonrpc_error, jsonrpc_result, named_field};
pub(crate) use call_meta::parse_call_meta;
pub(crate) use client_hint::{scoped_holder, valid_client_id, ClientHint};
pub(crate) use contract::{SOP, TASK_TITLE_INVALID_HINT};
pub(crate) use door::{Arrival, Caller};
pub(crate) use refusal::{rate_limited_data, rate_limited_message, RefusalFacts};
use registry::alias_target;
#[cfg(test)]
use registry::{input_schema, registry_tools, with_working_txn_arg};
pub(crate) use registry::{parse, ToolError};
pub(crate) use server::TxnResolution;
pub(crate) use server::{Answer, Call, CallContext, DeviceServer, TaskCapture};
#[cfg(test)]
pub(crate) use service::service_with_terminal;
pub(crate) use service::service_with_terminal_and_baselines;
pub(crate) use session::SessionHandle;
#[cfg(test)]
use txn_lifecycle::reap_idle;
use txn_lifecycle::spawn_txn_reaper;
pub(crate) use txn_lifecycle::{close_browser_session_on_end, record_owner_abort};

/// The base64 engine the file tools use: the standard alphabet, padded, as every client library emits.
pub(crate) const BASE64: base64::engine::general_purpose::GeneralPurpose =
    base64::engine::general_purpose::STANDARD;

/// The largest payload one `files.read` or `files.write` call moves.
///
/// The surface gives the capability this cap and the capability enforces it — a read from
/// metadata, before the file is opened. There is no second size check here.
pub(crate) const MAX_FILE_BYTES: usize = 1024 * 1024;

/// The exact declaration an idle reap writes on the receipt and its owner-abort audit pair.
const TXN_IDLE_REASON: &str = "the transaction was idle for 24 hours";

/// How much of a tool name an audit line keeps.
///
/// Registry names are short; only an unknown name can be long, and the body limit bounds it. Capping
/// the recorded name keeps one line bounded even then, so the audit file's own cap means something.
const MAX_AUDIT_TOOL_BYTES: usize = 128;

/// The wire spelling of a classified row, so the live feed carries the closed set's answer instead
/// of making a renderer parse arguments for meaning.
fn row_kind_name(kind: RowKind) -> &'static str {
    match kind {
        RowKind::SessionOpened => "session.opened",
        RowKind::SessionClosed => "session.closed",
        RowKind::GoalSet => "goal.set",
        RowKind::GoalCleared => "goal.cleared",
        RowKind::TxnStarted => "txn.started",
        RowKind::TxnCommitted => "txn.committed",
        RowKind::TxnAborted => "txn.aborted",
        RowKind::TaskStarted => "task.started",
        RowKind::TaskUpdated => "task.updated",
        RowKind::TaskEnded => "task.ended",
        RowKind::TaskExpired => "task.expired",
        RowKind::Call => "call",
        RowKind::CallDenied => "call.denied",
        RowKind::Unknown => "unknown",
    }
}

/// The gate's refusal for a client credential that is not working inside a session.
///
/// It is one sentence for both shapes the gate meets: a client that resolved no transaction at all,
/// and a client that passed a device-scope id. The rule is the same — work belongs to a session —
/// and so is the fix: create one, begin inside it, and pass `txn` on the calls that name none. A
/// device-scope begin is not offered here because it is not the client's to make (the console, the
/// panel and the install door are the doors that may).
///
/// The sentence names `terminal.create` only: `txn.begin {session}` binds to a live **terminal**
/// session (`capabilities/txn.rs::live_session`), and a browser target is not one. Offering a page
/// would send a client to `unknown_session`.
fn session_required(name: &str) -> String {
    format!(
        "{name}: session_required: this call must ride a session: create one with \
         `terminal.create`, then `txn.begin {{session, purpose}}` and pass `txn` on calls that \
         name no session; if the machine restarted, its sessions and transactions were reset — \
         create a new session and transaction"
    )
}

#[cfg(test)]
mod test_hooks;
#[cfg(test)]
use test_hooks::record_authorize_call;
#[cfg(test)]
pub(crate) use test_hooks::{authorize_calls, reset_authorize_calls};

#[cfg(test)]
mod refusal_tests {
    use super::*;
    use serde_json::json;

    /// A REFUSAL THAT NAMES THE FIELD, AND NEVER THE VALUE (the ninety-first list).
    #[test]
    fn a_bad_key_says_which_key() {
        #[derive(serde::Deserialize, Debug)]
        #[serde(deny_unknown_fields)]
        struct Exec {
            // Both fields are the SCHEMA this refusal is measured against; neither value is read.
            #[allow(dead_code)]
            command: String,
            #[allow(dead_code)]
            timeout_ms: Option<u64>,
        }
        // The measured case: `timeoutMs` instead of `timeout_ms`.
        let wrong_key = json!({ "command": "x", "timeoutMs": 5000 });
        let error = parse::<Exec>(wrong_key.as_object().unwrap().clone(), "runs.exec").unwrap_err();
        let ToolError::Arguments(sentence) = error else {
            panic!("a schema refusal")
        };
        assert_eq!(
            sentence, "runs.exec: the argument `timeoutMs` is not what this tool takes",
            "the caller learns WHICH key was wrong: {sentence}"
        );
        // And a missing key names itself too.
        let missing = json!({ "timeout_ms": 1 });
        let error = parse::<Exec>(missing.as_object().unwrap().clone(), "runs.exec").unwrap_err();
        let ToolError::Arguments(sentence) = error else {
            panic!("a schema refusal")
        };
        assert!(
            sentence.contains("`command`"),
            "the missing key is named: {sentence}"
        );
        // **AND A VALUE IS NEVER IN THE SENTENCE**, which is the rule the old comment argued for: a client
        // that put a secret in the wrong field must not read it back out of the refusal.
        let secret = json!({ "command": "x", "timeoutMs": "SENTINELVALUE" });
        let error = parse::<Exec>(secret.as_object().unwrap().clone(), "runs.exec").unwrap_err();
        let ToolError::Arguments(sentence) = error else {
            panic!("a schema refusal")
        };
        assert!(
            !sentence.contains("SENTINELVALUE"),
            "no value reaches the sentence: {sentence}"
        );
    }
}

#[cfg(test)]
mod tests;
