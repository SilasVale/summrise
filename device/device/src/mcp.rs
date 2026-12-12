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

use crate::capabilities::{browser, forward, memory, monitor, runs, terminal};
use crate::config::{Config, Release};
use crate::files_baseline::Baselines;
use crate::plugins::host::PluginHost;
use crate::restart;
use crate::store::Store;
use crate::txns::TxnRegistry;
use rmcp::model::CallToolResult;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use serde_json::{Map, Value};
use summrise_core::grant::Grant as ConsoleGrant;
#[cfg(test)]
use summrise_core::WORKING_TXN_ARG;
use summrise_core::{Holder, HolderKind, RowKind, SessionRef, Transport, TxnId, TxnPolicy};

mod audit;
mod audit_summary;
mod body_limit;
mod builders;
mod call_failure;
mod dispatch;
mod registry;
mod txn_lifecycle;

pub(crate) use audit::Audit;
use audit_summary::audit_tool;
#[cfg(test)]
use audit_summary::forward_list_keys;
pub(crate) use audit_summary::{end_line_facts, summarize_args};
pub(crate) use body_limit::limit_request_body;
#[cfg(test)]
pub(crate) use body_limit::MAX_BODY_BYTES;
pub(crate) use call_failure::CallFailure;
use call_failure::{jsonrpc_error, jsonrpc_result, named_field};
use registry::alias_target;
#[cfg(test)]
use registry::{input_schema, registry_tools, with_working_txn_arg};
pub(crate) use registry::{parse, ToolError};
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

/// The device's MCP handler: one session per client, one registry for every session.
#[derive(Clone)]
pub(crate) struct DeviceServer {
    files_root: PathBuf,
    files_shared_root: Option<PathBuf>,
    store: Store,
    release: Release,
    memory: Arc<memory::Memory>,
    terminal: Arc<terminal::PtyRegistry>,
    browser: Arc<browser::BrowserRegistry>,
    monitor: Arc<monitor::MonitorRegistry>,
    forwards: Arc<forward::ForwardRegistry>,
    runs: Arc<runs::Runs>,
    audit: Arc<Audit>,
    txns: Arc<TxnRegistry>,
    nonces: crate::remote::NonceLog,
    /// Single-use holder proofs, shared with the ops/panel doors.
    principal_replay: crate::principal::ReplayLog,
    /// `SUMMRISE_C1_VERIFY=1`: the new frame member is read; off, it is ignored like an old device.
    c1_verify: bool,
    supervised: bool,
    restart: restart::Hook,
    update_check: Option<Arc<crate::update_check::UpdateChecker>>,
    plugins: Arc<PluginHost>,
    bus: Option<Arc<summrise_bus::Bus>>,
    /// The one boot-scoped pre-write baseline store, shared with the panel. Captures at the
    /// `files.write` seam reach this instance; a restart builds a fresh one.
    baselines: Arc<Baselines>,
    /// The pinned peer-revocation snapshot, shared by the console, mesh and admission doors.
    revocations: Arc<crate::revocations::RevocationPin>,
}

/// One tool call, after a door has parsed whatever carried it.
///
/// The MCP door turns `tools/call` into this, the console channel turns its frame into this, and
/// the mesh turns its admitted request into this. Everything after is one path: policy, the
/// journal pair, the capability or plugin, and the answer.
pub(crate) struct Call<'a> {
    pub tool: &'a str,
    pub arguments: Map<String, Value>,
    pub caller: Caller<'a>,
}

/// The transaction a call would ride, as the gate resolved it before `authorize`.
///
/// `policy` decides whether the gate even looks; `session` is the session the call names (from the
/// tool → argument map, never from a renderer's parse); `candidate` is what resolution found, and
/// `counted` is the same candidate when a refusal should be counted against it (only a `Required`
/// call). `carried` is what the audit and the live event name: for a Required call it is the
/// candidate, and for `txn.commit`/`txn.abort` it is the record the call ends.
struct TxnResolution {
    policy: TxnPolicy,
    session: Option<SessionRef>,
    candidate: Option<TxnId>,
    counted: Option<TxnId>,
    carried: Option<TxnId>,
}

/// What the dispatch path answered, and the journal row the answer belongs to.
pub(crate) struct Answer {
    pub outcome: Result<CallToolResult, CallFailure>,
    pub journal_seq: Option<u64>,
}

#[derive(Clone, Copy)]
pub(crate) enum Caller<'a> {
    Owner,
    Granted {
        grant: &'a ConsoleGrant,
        arrival: Arrival,
        peer: Option<&'a str>,
        trace: Option<&'a str>,
    },
    // The variant lands before the console's frame format switches to it (both must ship
    // together); until then only the test constructs it.
    #[allow(dead_code)]
    Console {
        token_id: &'a str,
        scopes: &'a [String],
        allow_destructive: bool,
        arrival: Arrival,
        trace: Option<&'a str>,
    },
    /// A verified portable principal; the id is used only for the `Ctx` subject, never in audit.
    Principal {
        principal: &'a crate::principal::AdmittedPrincipal,
        arrival: Arrival,
        trace: Option<&'a str>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Arrival {
    Loopback,
    Panel,
    Console,
    Mesh,
}

impl Arrival {
    /// The value the audit line carries.
    fn as_str(self) -> &'static str {
        match self {
            Arrival::Loopback => "loopback",
            Arrival::Panel => "panel",
            Arrival::Console => "console",
            Arrival::Mesh => "mesh",
        }
    }

    /// How `core`'s authorization reads this arrival.
    fn transport(self) -> Transport {
        match self {
            // The panel is this machine's operator, exactly as the install-token surface is.
            Arrival::Loopback | Arrival::Panel => Transport::Loopback,
            Arrival::Console => Transport::Console,
            // A mesh peer is remote however it was reached, so an absent grant is `NoGrant` rather
            // than the loopback default deny.
            Arrival::Mesh => Transport::Relay,
        }
    }
}

impl<'a> Caller<'a> {
    /// The door this call arrived through, derived once and carried through the whole call.
    ///
    /// It is attribution only (decision §3.1): no rule asks it for permission. The direct `/mcp`
    /// door is [`Caller::Owner`], so a client that presents the install token is `install`, not a
    /// token id the wire never carried; the console's own name for the operator is the `console`
    /// door, and every other console identity is the token whose record id it carries. A grant's
    /// arrival is the door (`grant` through the console, `mesh` from a peer).
    fn holder(self) -> Holder {
        match self {
            Caller::Owner => Holder::install(),
            Caller::Granted { arrival, .. } => Holder {
                kind: match arrival {
                    Arrival::Mesh => HolderKind::Mesh,
                    Arrival::Loopback | Arrival::Panel | Arrival::Console => HolderKind::Grant,
                },
                token_id: None,
            },
            Caller::Console { token_id, .. } => {
                if token_id == "operator" {
                    Holder {
                        kind: HolderKind::Console,
                        token_id: Some("operator".to_owned()),
                    }
                } else {
                    Holder {
                        kind: HolderKind::Token,
                        token_id: Some(token_id.to_owned()),
                    }
                }
            }
            Caller::Principal { arrival, .. } => Holder {
                kind: match arrival {
                    Arrival::Mesh => HolderKind::Mesh,
                    Arrival::Loopback | Arrival::Panel | Arrival::Console => HolderKind::Grant,
                },
                token_id: None,
            },
        }
    }

    /// How this caller's call arrived.
    fn arrival(self) -> Arrival {
        match self {
            Caller::Owner => Arrival::Loopback,
            Caller::Granted { arrival, .. } => arrival,
            Caller::Console { arrival, .. } => arrival,
            Caller::Principal { arrival, .. } => arrival,
        }
    }

    /// The calling channel's pinned public key in hex, when the wire authenticates one.
    fn peer(self) -> Option<&'a str> {
        match self {
            Caller::Owner => None,
            Caller::Granted { peer, .. } => peer,
            Caller::Console { .. } => None,
            Caller::Principal { .. } => None,
        }
    }

    /// The `trace.call` the sending console minted for this exchange, when it sent one.
    fn trace(self) -> Option<&'a str> {
        match self {
            Caller::Owner => None,
            Caller::Granted { trace, .. } => trace,
            Caller::Console { trace, .. } => trace,
            Caller::Principal { trace, .. } => trace,
        }
    }

    /// What the journal's `subject` says the call came from: the token record when a token proved
    /// it, the wire otherwise. The id is the audit line's `token_id`, never the `srm_` secret.
    fn subject(self) -> Option<Value> {
        match self {
            Caller::Owner => Some(serde_json::json!({ "door": "loopback" })),
            Caller::Granted { arrival, .. } => {
                Some(serde_json::json!({ "door": arrival.as_str() }))
            }
            Caller::Console { token_id, .. } => Some(serde_json::json!({ "token": token_id })),
            Caller::Principal { arrival, .. } => {
                Some(serde_json::json!({ "door": arrival.as_str() }))
            }
        }
    }
}

/// The record id of the permanent token that authenticated this call, when one did.
fn token_id_of(caller: Caller<'_>) -> Option<&str> {
    match caller {
        Caller::Console { token_id, .. } => Some(token_id),
        Caller::Owner | Caller::Granted { .. } => None,
        Caller::Principal { .. } => None,
    }
}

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
        RowKind::Call => "call",
        RowKind::CallDenied => "call.denied",
        RowKind::Unknown => "unknown",
    }
}

/// The MCP service the HTTP router mounts at `/mcp`.
///
/// Stateful sessions and SSE responses: the standard streamable-HTTP shape, which an rmcp client
/// speaks without configuration. The allowed hosts are rmcp's loopback default, matching the only
/// address this device listens on. `limits` is the terminal capability's; production passes
/// [`terminal::Limits::default`], and an in-process test shortens the write bound. `restart` is the
/// router's one hook: the same closure the panel's enrollment asks, so both supervised paths exit by
/// the same code.
/// The service and the registries the device owns behind it. Named so the run loop can take the
/// runs handle without another long tuple in every caller's signature.
pub(crate) type ServiceWithRegistries = (
    StreamableHttpService<DeviceServer, LocalSessionManager>,
    Arc<terminal::PtyRegistry>,
    Arc<browser::BrowserRegistry>,
    Arc<TxnRegistry>,
    Arc<runs::Runs>,
);

/// The MCP service plus the terminal, browser, transaction and run registries behind it, so the
/// device's own panel can list the live sessions without a second registry, and the run loop can
/// shut the browser down and drain accepted workers before the process ends: one machine, one set
/// of terminals, one browser.
#[cfg(test)] // only the terminal wiring test calls the 10-argument form; the router shares a store
#[allow(clippy::too_many_arguments)] // one argument per capability the process owns, like `router_with`
pub(crate) fn service_with_terminal(
    config: &Config,
    limits: terminal::Limits,
    audit: Arc<Audit>,
    console: Option<crate::console::ConsoleEndpoint>,
    mesh: Option<crate::mesh::MeshLink>,
    restart: restart::Hook,
    plugins: Arc<PluginHost>,
    update_check: Option<Arc<crate::update_check::UpdateChecker>>,
    bus: Option<Arc<summrise_bus::Bus>>,
    boot: &str,
) -> ServiceWithRegistries {
    // A caller with no panel (an in-process test) gets its own fresh store; it never has to share
    // captures with anything. The router uses the `_and_baselines` form below so one store is shared
    // by the MCP capture seam and the panel's read side.
    service_with_terminal_and_baselines(
        config,
        limits,
        audit,
        console,
        mesh,
        restart,
        plugins,
        update_check,
        bus,
        boot,
        Arc::new(Baselines::new()),
        crate::remote::NonceLog::new(),
        crate::principal::ReplayLog::new(),
    )
}

/// Arm the shared revocation pin from disk, unconditionally, before any spawn.
///
/// A pin file this boot cannot verify (no pinned key, no workspace pin, or no console link
/// at all) must fail closed from the first admission, not only when `spawn_with_key` happens
/// to run its verified load. A later verified load still installs the snapshot and clears
/// the mark; with no file on disk the mark is a no-op and a never-pinned device is unchanged.
fn arm_revocation_pin_from_disk(server: &DeviceServer) {
    server.revocations().mark_unreadable_if_file_present();
}

/// The same service, with the caller's one boot-scoped baseline store shared into it.
#[allow(clippy::too_many_arguments)] // one argument per capability the process owns, like `router_with`
pub(crate) fn service_with_terminal_and_baselines(
    config: &Config,
    limits: terminal::Limits,
    audit: Arc<Audit>,
    console: Option<crate::console::ConsoleEndpoint>,
    mesh: Option<crate::mesh::MeshLink>,
    restart: restart::Hook,
    plugins: Arc<PluginHost>,
    update_check: Option<Arc<crate::update_check::UpdateChecker>>,
    bus: Option<Arc<summrise_bus::Bus>>,
    boot: &str,
    baselines: Arc<Baselines>,
    nonces: crate::remote::NonceLog,
    principal_replay: crate::principal::ReplayLog,
) -> ServiceWithRegistries {
    let server = DeviceServer::new_with_plugins(config, limits, plugins)
        .with_txn_boot(boot)
        .with_restart(restart)
        .with_audit(audit)
        .with_update_check(update_check)
        .with_bus(bus.clone())
        .with_baselines(baselines)
        .with_nonces(nonces)
        .with_principal_replay(principal_replay);
    // The revocation pin is armed before either spawn below: console and mesh are
    // independently optional, so hanging this on the console's verified-load path would
    // leave the mesh doors open whenever the console link is absent.
    arm_revocation_pin_from_disk(&server);
    let terminal = Arc::clone(&server.terminal);
    let browser = Arc::clone(&server.browser);
    let txns = Arc::clone(&server.txns);
    // The run loop owns the last act too: the same registry the MCP service serves is the one
    // whose still-live workers must be bounded at shutdown.
    let runs = Arc::clone(&server.runs);
    terminal.attach_txn_cleanup(Arc::clone(&txns), Arc::clone(&server.audit));
    terminal.attach_browser_cleanup(Arc::clone(&browser));
    spawn_txn_reaper(
        Arc::clone(&txns),
        Arc::clone(&server.audit),
        Arc::clone(&browser),
    );
    if let Some(bus) = &bus {
        terminal.attach_bus(Arc::clone(bus));
        server.plugins.attach_bus(Arc::clone(bus));
    }
    // A rule created in an earlier boot must be LISTENING before any client asks about it, so the
    // executors start with the device rather than with the first `forward.list`.
    server.forwards.start();
    // The sweeper is the device's, not a client's: it holds a weak reference, so the children are
    // closed when the service (and its registry) is dropped.
    server.terminal.spawn_sweeper();
    // The monitors' probe loops belong to the registry, not to an MCP session; a loaded watch
    // starts probing at startup, before any client asks for its status.
    server.monitor.spawn();
    // The console link reaches the same handler the loopback surface does, so a call and its audit
    // line are the same code whichever transport delivered it.
    if let Some(endpoint) = console {
        crate::console::spawn(endpoint, server.clone());
    }
    // A mesh peer reaches the same handler too, over the device's own identity instead of the
    // console's WebSocket. Both are armed only when the operator configured them.
    if let Some(link) = mesh {
        // The slot the serving session publishes its `DialHandle` into, by join
        // generation; entry target forwarding (C3-5 S3) reads the same slot.
        crate::mesh::spawn(link, server.clone(), crate::mesh::DialSlot::new());
    }
    (
        StreamableHttpService::new(
            move || Ok(server.clone()),
            Default::default(),
            StreamableHttpServerConfig::default(),
        ),
        terminal,
        browser,
        txns,
        runs,
    )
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
         name no session"
    )
}

// How many times the one decision function was called on this thread. Test-only instrumentation
// for the single-pass invariant: the count is asserted, never read by production code. A
// thread-local keeps one test's count out of another's (the test runtime is current-thread, so a
// call and its assertion share one).
#[cfg(test)]
thread_local! {
    static AUTHORIZE_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Start counting from zero for this thread.
#[cfg(test)]
pub(crate) fn reset_authorize_calls() {
    AUTHORIZE_CALLS.with(|calls| calls.set(0));
}

/// The authorize calls since the last reset on this thread.
#[cfg(test)]
pub(crate) fn authorize_calls() -> usize {
    AUTHORIZE_CALLS.with(std::cell::Cell::get)
}

#[cfg(test)]
fn record_authorize_call() {
    AUTHORIZE_CALLS.with(|calls| calls.set(calls.get() + 1));
}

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
