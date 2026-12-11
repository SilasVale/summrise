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

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::http::{header, Request, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ErrorCode,
    Implementation, ListToolsResult, PaginatedRequestParams, ProtocolVersion, ServerCapabilities,
    ServerConfig, Tool, ToolAnnotations, ToolsCapability,
};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ErrorData as McpError, ServerHandler};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Map, Value};
use summrise_core::grant::{Grant as ConsoleGrant, CLOCK_SKEW_MS};
use summrise_core::{
    authorize, registry, ApprovalState, Ctx, Decision, Holder, HolderKind, RowKind, SessionRef,
    Subject, ToolCall, ToolDef, Transport, TxnId, TxnPolicy, WORKING_TXN_ARG,
};
use tokio::io::AsyncWriteExt;

use crate::capabilities::{browser, forward, memory, monitor, runs, terminal};
use crate::config::{Config, Release};
use crate::files_baseline::Baselines;
use crate::plugins::host::PluginHost;
use crate::restart;
use crate::store::Store;
use crate::txns::{Receipt, TxnRegistry, TXN_IDLE_TIMEOUT_MS, TXN_REAP_INTERVAL_MS};

/// The base64 engine the file tools use: the standard alphabet, padded, as every client library emits.
pub(crate) const BASE64: base64::engine::general_purpose::GeneralPurpose =
    base64::engine::general_purpose::STANDARD;

/// The largest payload one `files.read` or `files.write` call moves.
///
/// The surface gives the capability this cap and the capability enforces it — a read from
/// metadata, before the file is opened. There is no second size check here.
pub(crate) const MAX_FILE_BYTES: usize = 1024 * 1024;

/// The largest request body `/mcp` accepts, before rmcp parses any JSON.
///
/// 8 MiB leaves room for JSON escaping: a 1 MiB text can serialize to ~6 MiB, so every payload the
/// per-tool caps admit fits. A 10 GB `Content-Length` is refused from the header, and an oversized
/// chunked body fails while it is collected; neither reaches serde or a capability.
pub(crate) const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;

/// How many trailing lines `terminal.screen` returns when the caller names no count.
/// The terminal size `terminal.create` uses when the caller names none.
/// The largest the audit file may become before it is rotated to `events.1.jsonl`.
const AUDIT_MAX_BYTES: u64 = 64 * 1024 * 1024;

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

/// Start the device's idle-transaction reaper.
///
/// The task holds only a weak reference to the registry, so dropping the service and its returned
/// registry ends the loop at the next tick. Audit I/O happens after the registry lock is released.
fn spawn_txn_reaper(
    txns: Arc<TxnRegistry>,
    audit: Arc<Audit>,
    browser: Arc<browser::BrowserRegistry>,
) {
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        eprintln!(
            "summrise-device: no Tokio runtime; the transaction idle reaper is not running in this process"
        );
        return;
    };
    let weak = Arc::downgrade(&txns);
    handle.spawn(async move {
        let mut ticker =
            tokio::time::interval(std::time::Duration::from_millis(TXN_REAP_INTERVAL_MS));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            let Some(txns) = weak.upgrade() else {
                break;
            };
            reap_idle(&txns, &audit, browser.as_ref(), crate::http::now_ms()).await;
        }
    });
}

/// Close a work session's broker contexts at the moment its session or transaction ends.
///
/// One helper for `txn.commit`/`txn.abort`, the idle reaper and terminal-session close, so no cleanup
/// waits for a later `browser.*` call. Device-scope work has no session owner, and `off`/`shadow`
/// modes have no broker contexts; both are harmless no-ops.
pub(crate) async fn close_browser_session_on_end(
    browser: &browser::BrowserRegistry,
    session: Option<&str>,
) {
    if let Some(session) = session {
        browser.close_broker_session(session).await;
    }
}

/// One deterministic reaper pass: end idle records first, then best-effort audit each owner abort.
async fn reap_idle(
    txns: &TxnRegistry,
    audit: &Audit,
    browser: &browser::BrowserRegistry,
    now_ms: i64,
) {
    let cutoff_ms = now_ms.saturating_sub(TXN_IDLE_TIMEOUT_MS);
    let receipts = txns.expire_idle(cutoff_ms, now_ms, TXN_IDLE_REASON);
    for receipt in receipts {
        close_browser_session_on_end(browser, receipt.session.as_ref().map(SessionRef::as_str))
            .await;
        record_owner_abort(audit, &receipt, TXN_IDLE_REASON, now_ms).await;
    }
}

/// Write the synthetic panel-owner `txn.abort` pair for an automatic cleanup.
///
/// Cleanup has already changed the registry. A missing authorization row is logged and returns;
/// neither it nor a failed end row can leave the transaction working or stop later receipts.
pub(crate) async fn record_owner_abort(audit: &Audit, receipt: &Receipt, reason: &str, at_ms: i64) {
    let id = audit.next_id();
    let args = format!("reason={reason}");
    if !audit
        .begin(
            id,
            at_ms,
            "txn.abort",
            "allow",
            Arrival::Panel,
            None,
            None,
            Some(&args),
            Some(receipt.txn.as_str()),
            false,
        )
        .await
    {
        eprintln!(
            "summrise-device: could not audit owner abort for {}: the authorization line was not written",
            receipt.txn.as_str()
        );
        return;
    }
    audit
        .end(
            id,
            at_ms,
            true,
            None,
            Arrival::Panel,
            None,
            None,
            Some(crate::txns::state_name(receipt.state)),
            None,
            Some(receipt.txn.as_str()),
        )
        .await;
}

pub(crate) async fn limit_request_body(request: Request<Body>, next: Next) -> Response {
    if let Some(declared) = request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
    {
        if declared > MAX_BODY_BYTES as u64 {
            return payload_too_large(declared);
        }
    }

    let (parts, body) = request.into_parts();
    let bytes: Bytes = match axum::body::to_bytes(body, MAX_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => return payload_too_large(0),
    };
    next.run(Request::from_parts(parts, Body::from(bytes)))
        .await
}

fn payload_too_large(declared: u64) -> Response {
    let detail = if declared > 0 {
        format!("the request body is {declared} bytes; the MCP limit is {MAX_BODY_BYTES}")
    } else {
        format!("the request body exceeds the MCP limit of {MAX_BODY_BYTES} bytes")
    };
    (StatusCode::PAYLOAD_TOO_LARGE, detail).into_response()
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

impl DeviceServer {
    /// The live terminals, so the console's channel can follow one without a tool call per chunk.
    ///
    /// The registry is the same one every `terminal.*` tool uses, so a subscription reads exactly
    /// what a `terminal.read` would have answered — and the session's idle clock is refreshed by the
    /// same `read_wait`.
    pub(crate) fn terminal_registry(&self) -> Arc<terminal::PtyRegistry> {
        Arc::clone(&self.terminal)
    }

    /// The process's transaction registry, shared with the panel so a human's operations and a
    /// client's calls are records in the same store.
    #[cfg(test)]
    pub(crate) fn txns(&self) -> &Arc<TxnRegistry> {
        &self.txns
    }

    /// A server over a host loaded from `config.data`. Production builds its host once at boot and
    /// uses [`DeviceServer::new_with_plugins`]; tests use this constructor and keep the host private.
    #[cfg(test)]
    pub(crate) fn new(config: &Config, limits: terminal::Limits) -> DeviceServer {
        // Boot starts nothing: `start_all` is the device's call, after it has decided to serve. A
        // server built by a test (`console_server`, `restart_server`) gets an empty host.
        DeviceServer::new_with_plugins(config, limits, Arc::new(PluginHost::load(&config.data)))
    }

    /// The same server over a host the device already built, so boot loads the registry once.
    pub(crate) fn new_with_plugins(
        config: &Config,
        limits: terminal::Limits,
        plugins: Arc<PluginHost>,
    ) -> DeviceServer {
        let audit = Arc::new(Audit::new(&config.data));
        DeviceServer {
            files_root: config.files_root.clone(),
            files_shared_root: config.files_shared_root.clone(),
            store: Store::new(&config.install, &config.data, config.release()),
            release: config.release(),
            memory: Arc::new(memory::Memory::new(&config.data)),
            terminal: Arc::new(terminal::PtyRegistry::new(
                Store::new(&config.install, &config.data, config.release()),
                audit.write_lock(),
                limits,
            )),
            browser: Arc::new(browser::BrowserRegistry::new(&config.data, &config.install)),
            monitor: Arc::new(monitor::MonitorRegistry::new(&config.data)),
            forwards: Arc::new(forward::ForwardRegistry::new(&config.data)),
            runs: Arc::new(runs::Runs::new(&config.data, &config.files_root)),
            audit,
            txns: Arc::new(TxnRegistry::new("test")),
            nonces: crate::remote::NonceLog::new(),
            principal_replay: crate::principal::ReplayLog::new(),
            c1_verify: crate::remote::c1_verify_enabled(),
            supervised: config.supervised,
            restart: restart::none(),
            update_check: None,
            plugins,
            bus: None,
            baselines: Arc::new(Baselines::new()),
            revocations: crate::revocations::shared(&config.data),
        }
    }

    /// The one pinned revocation snapshot every door reads.
    pub(crate) fn revocations(&self) -> &Arc<crate::revocations::RevocationPin> {
        &self.revocations
    }

    /// Scope this process's transaction ids to the boot nonce minted at startup.
    ///
    /// [`DeviceServer::new_with_plugins`] builds a `test`-scoped registry so a bare test server has
    /// a deterministic id; the process passes the real nonce here before anything is served, so an
    /// id minted after a restart can never equal one a previous boot left in the audit tail.
    pub(crate) fn with_txn_boot(mut self, boot: &str) -> DeviceServer {
        self.txns = Arc::new(TxnRegistry::new(boot));
        self
    }

    /// Replace the plugin host with a scripted one. Tests only: boot passes the shared host through
    /// [`DeviceServer::new_with_plugins`].
    #[cfg(test)]
    pub(crate) fn with_plugins(mut self, plugins: Arc<PluginHost>) -> DeviceServer {
        self.plugins = plugins;
        self
    }

    /// Install the router's one restart hook. `new` defaults to "never restart", so a server built
    /// without a router (a test, a console handler fixture) is safe by default.
    pub(crate) fn with_restart(mut self, restart: restart::Hook) -> DeviceServer {
        self.restart = restart;
        self
    }

    /// Install the process's one update checker, which the console channel asks on a wake.
    pub(crate) fn with_update_check(
        mut self,
        checker: Option<Arc<crate::update_check::UpdateChecker>>,
    ) -> DeviceServer {
        self.update_check = checker;
        self
    }

    /// The checker this server asks when the console channel comes back, if the device has one.
    pub(crate) fn update_checker(&self) -> Option<&Arc<crate::update_check::UpdateChecker>> {
        self.update_check.as_ref()
    }

    /// The store, whose data directory holds what the facts report (the boot journal, the swap files).
    pub(crate) fn store(&self) -> &Store {
        &self.store
    }

    /// The grant nonces this device has admitted.
    pub(crate) fn nonces(&self) -> &crate::remote::NonceLog {
        &self.nonces
    }

    /// The one replay log shared by the MCP, mesh, ops and panel doors.
    pub(crate) fn principal_replay(&self) -> &crate::principal::ReplayLog {
        &self.principal_replay
    }

    /// Share the process's one holder-proof replay log across every door.
    pub(crate) fn with_principal_replay(
        mut self,
        replay: crate::principal::ReplayLog,
    ) -> DeviceServer {
        self.principal_replay = replay;
        self
    }

    /// Whether this build carries the principal credential at the real doors.
    pub(crate) fn c1_verify(&self) -> bool {
        self.c1_verify
    }

    /// Test-only override of `SUMMRISE_C1_VERIFY` (the process reads the env at construction).
    #[cfg(test)]
    pub(crate) fn with_c1_verify(mut self, enabled: bool) -> DeviceServer {
        self.c1_verify = enabled;
        self
    }

    /// Share the process's one audit with the panel, so a session the operator opens from the page
    /// lands in the same file as the calls an AI client makes.
    pub(crate) fn with_bus(mut self, bus: Option<Arc<summrise_bus::Bus>>) -> DeviceServer {
        self.bus = bus;
        self
    }

    /// The event journal this server publishes to, when one opened.
    pub(crate) fn bus(&self) -> Option<Arc<summrise_bus::Bus>> {
        self.bus.clone()
    }

    pub(crate) fn with_audit(mut self, audit: Arc<Audit>) -> DeviceServer {
        self.audit = audit;
        self
    }

    /// Share the router's one boot-scoped baseline store with this server, so a `files.write`
    /// capture and the panel's later read address the same in-memory record.
    pub(crate) fn with_baselines(mut self, baselines: Arc<Baselines>) -> DeviceServer {
        self.baselines = baselines;
        self
    }

    /// Share the process's one nonce log.
    ///
    /// The MCP service and the panel's frame route admit the same console grants; one log means one
    /// consent is one use whichever transport presented it.
    pub(crate) fn with_nonces(mut self, nonces: crate::remote::NonceLog) -> DeviceServer {
        self.nonces = nonces;
        self
    }

    #[allow(clippy::too_many_arguments)]
    async fn audit_begin(
        &self,
        id: u64,
        ts_ms: i64,
        tool: &str,
        decision: &str,
        arrival: Arrival,
        peer: Option<&str>,
        token_id: Option<&str>,
        args: Option<&str>,
        txn: Option<&TxnId>,
        call: Option<&str>,
        bootstrap: bool,
    ) -> bool {
        self.audit
            .begin_traced(
                id,
                ts_ms,
                tool,
                decision,
                arrival,
                peer,
                token_id,
                args,
                txn.map(TxnId::as_str),
                call,
                bootstrap,
            )
            .await
    }

    /// Publish one half of a call's journal pair, when this process has a journal.
    ///
    /// §4.2 of the architecture: a call is exactly two events, `call.started` and then
    /// `call.finished` or `call.denied`, both carrying the same `trace.call`, so a reader can always
    /// pair them. The pair is the device journal's record of what ran here; the console's audit line
    /// for the same proxied call carries the same trace, which is what lets a reader join the two
    /// records instead of guessing from timestamps. `subject` names the device when the caller knows
    /// it, and `payload` is the facts the row needs: the tool, and the outcome when it has one.
    fn publish_call_event(
        &self,
        kind: &str,
        call: &str,
        subject: Option<Value>,
        payload: Value,
    ) -> Option<u64> {
        let bus = self.bus.as_ref()?;
        let envelope = bus
            .publish_traced(
                summrise_bus::Plane::Control,
                kind,
                subject,
                Some(call),
                payload,
            )
            .ok()?;
        Some(envelope.seq)
    }

    #[allow(clippy::too_many_arguments)]
    async fn audit_end(
        &self,
        id: u64,
        ok: bool,
        error_kind: Option<&'static str>,
        arrival: Arrival,
        peer: Option<&str>,
        token_id: Option<&str>,
        outcome: Option<&str>,
        run_id: Option<&str>,
        txn: Option<&TxnId>,
    ) {
        self.audit
            .end(
                id,
                crate::http::now_ms(),
                ok,
                error_kind,
                arrival,
                peer,
                token_id,
                outcome,
                run_id,
                txn.map(TxnId::as_str),
            )
            .await;
    }

    fn next_call_id(&self) -> u64 {
        self.audit.next_id()
    }

    pub(crate) async fn audit_refused(
        &self,
        tool: &str,
        error_kind: &'static str,
        arrival: Arrival,
        peer: Option<&str>,
    ) {
        let id = self.next_call_id();
        let now_ms = crate::http::now_ms();
        self.audit_begin(
            id, now_ms, tool, "deny", arrival, peer, None, None, None, None, false,
        )
        .await;
        self.audit_end(
            id,
            false,
            Some(error_kind),
            arrival,
            peer,
            None,
            None,
            None,
            None,
        )
        .await;
    }

    /// One tool call, after the door has parsed whatever carried it.
    ///
    /// The MCP door turns `tools/call` into this, the console channel turns its frame into this,
    /// and the mesh turns its admitted request into this. Everything after is the same: policy,
    /// the journal pair, the capability or plugin, and the answer.
    pub(crate) async fn dispatch(&self, call: Call<'_>) -> Answer {
        let (outcome, journal_seq) = self
            .execute_call(call.tool, call.arguments, call.caller)
            .await;
        Answer {
            outcome,
            journal_seq,
        }
    }

    pub(crate) async fn handle(&self, request: &Value, caller: Caller<'_>) -> Value {
        self.handle_acknowledged(request, caller).await.0
    }

    pub(crate) async fn handle_acknowledged(
        &self,
        request: &Value,
        caller: Caller<'_>,
    ) -> (Value, Option<u64>) {
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let method = request.get("method").and_then(Value::as_str);
        let Some(method) = method else {
            return (
                jsonrpc_error(id, ErrorCode::INVALID_REQUEST.0, "invalid request"),
                None,
            );
        };

        match method {
            "initialize" => (
                jsonrpc_result(
                    id,
                    json!({
                        "protocolVersion": "2025-06-18",
                        "capabilities": { "tools": { "listChanged": false } },
                        "serverInfo": {
                            "name": "summrise-device",
                            "version": env!("CARGO_PKG_VERSION"),
                        },
                    }),
                ),
                None,
            ),
            "ping" => (jsonrpc_result(id, json!({})), None),
            "tools/list" => (
                jsonrpc_result(id, json!({ "tools": self.advertised_tools() })),
                None,
            ),
            "tools/call" => {
                let params = request.get("params");
                let name = params
                    .and_then(|params| params.get("name"))
                    .and_then(Value::as_str)
                    .filter(|name| !name.is_empty());
                let Some(name) = name else {
                    return (
                        jsonrpc_error(
                            id,
                            ErrorCode::INVALID_PARAMS.0,
                            "invalid params: tools/call requires params.name",
                        ),
                        None,
                    );
                };
                let arguments = params
                    .and_then(|params| params.get("arguments"))
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();

                let Answer {
                    outcome,
                    journal_seq,
                } = self
                    .dispatch(Call {
                        tool: name,
                        arguments,
                        caller,
                    })
                    .await;
                let response = match outcome {
                    Ok(result) => match serde_json::to_value(&result) {
                        Ok(result) => jsonrpc_result(id, result),
                        Err(error) => jsonrpc_error(
                            id,
                            ErrorCode::INTERNAL_ERROR.0,
                            &format!("the tool result could not be serialized: {error}"),
                        ),
                    },
                    // A capability refusal is MCP's tool-level error, not a protocol failure.
                    // A refusal that names facts carries them in `structuredContent`, beside the
                    // sentence a person reads.
                    Err(CallFailure::Refused(message)) => {
                        let result = CallToolResult::error(vec![ContentBlock::text(message)]);
                        match serde_json::to_value(&result) {
                            Ok(result) => jsonrpc_result(id, result),
                            Err(error) => jsonrpc_error(
                                id,
                                ErrorCode::INTERNAL_ERROR.0,
                                &format!("the tool refusal could not be serialized: {error}"),
                            ),
                        }
                    }
                    Err(CallFailure::RefusedNamed(message, data)) => {
                        let mut result = CallToolResult::error(vec![ContentBlock::text(message)]);
                        result.structured_content = Some(data);
                        match serde_json::to_value(&result) {
                            Ok(result) => jsonrpc_result(id, result),
                            Err(error) => jsonrpc_error(
                                id,
                                ErrorCode::INTERNAL_ERROR.0,
                                &format!("the tool refusal could not be serialized: {error}"),
                            ),
                        }
                    }
                    Err(failure) => jsonrpc_error(id, failure.code(), failure.message()),
                };
                (response, journal_seq)
            }
            _ => (
                jsonrpc_error(
                    id,
                    ErrorCode::METHOD_NOT_FOUND.0,
                    &format!("method not found: {method}"),
                ),
                None,
            ),
        }
    }
    async fn execute_call(
        &self,
        name: &str,
        mut arguments: Map<String, Value>,
        caller: Caller<'_>,
    ) -> (Result<CallToolResult, CallFailure>, Option<u64>) {
        // **A STABLE ALIAS IS THE SAME TOOL.** A harness registers a dotted MCP name under a
        // normalized name plus a hash (`runs_exec_<12 hex>`); the underscore form is advertised
        // beside it, and this is where it becomes the registry's own name. An exact name always
        // wins, and an unknown name is left alone so the ordinary unknown-tool refusal answers it.
        let name = if self.plugins.destructive(name).is_some() {
            name
        } else {
            alias_target(name).unwrap_or(name)
        };
        let now_ms = crate::http::now_ms();
        let id = self.next_call_id();
        let arrival = caller.arrival();
        // Derived once per call, from the authenticated caller: the session it opens and any claim
        // it writes carry this door, and no later step can substitute another.
        let holder = caller.holder();
        let peer = caller.peer();
        let args_summary = summarize_args(name, &arguments);
        let args_summary = args_summary.as_deref();
        let action = arguments
            .get("action")
            .and_then(Value::as_str)
            .map(str::to_owned);
        // The trace the journal's pair carries: the console's own when its frame named one, so the
        // device journal and the console's audit line join on it — otherwise this device's, unique
        // per call and per process. It is minted before the first event, so a lost second half
        // still leaves a started event a reader can name.
        let trace = match caller.trace() {
            Some(trace) if !trace.is_empty() => trace.to_owned(),
            _ => format!("call-{id}"),
        };
        let subject = caller.subject();
        // **RESOLUTION COMES BEFORE `authorize`.** The explicit argument, the named session's
        // working transaction and the caller's device-scope transaction are looked up first, so a
        // call the grant denies, a call the gate refuses and a call that never reaches a capability
        // all carry the same transaction on their audit row and count as a refusal of it. A lookup
        // refuses nothing yet; the policy gate below decides.
        let resolution = match self.resolve_txn(name, &arguments, &holder) {
            Ok(resolution) => resolution,
            Err((kind, message)) => {
                let _started = self.publish_call_event(
                    "call.started",
                    &trace,
                    subject.clone(),
                    json!({
                        "tool": name,
                        "door": arrival.as_str(),
                        "txn": Value::Null,
                        "row_kind": row_kind_name(RowKind::of_row(name, action.as_deref(), "call.started")),
                    }),
                );
                let seq = self
                    .audit_denial(
                        id,
                        name,
                        "deny",
                        kind,
                        arrival,
                        peer,
                        token_id_of(caller),
                        args_summary,
                        None,
                        None,
                        &trace,
                        subject,
                    )
                    .await;
                return (Err(CallFailure::Refused(message)), seq);
            }
        };
        // The record id of the permanent token that authenticated this call, when one did. It is
        // what an operator revokes and what the console's own audit names; without it a token call
        // is indistinguishable from a console-signed grant in the device's log.
        let token_id = token_id_of(caller);
        // §4.2: every call is a pair, and the started half is written before anything can have a
        // side effect. A crash between the halves leaves a started event with no outcome, which is
        // the honest record of a call whose answer was never written.
        let _started = self.publish_call_event(
            "call.started",
            &trace,
            subject.clone(),
            json!({
                "tool": name,
                "door": arrival.as_str(),
                "txn": resolution.carried.as_ref().map(TxnId::as_str),
                "row_kind": row_kind_name(RowKind::of_row(name, action.as_deref(), "call.started")),
            }),
        );

        // A built-in's flag is the registry's; a plugin tool's is the flag its running plugin
        // advertises. `None` from both is a name the device does not offer, and a name it does not
        // offer is denied before any capability runs.
        let destructive = match registry::is_destructive(name) {
            Some(destructive) => destructive,
            None => match self.plugin_tool_destructive(name) {
                Some(destructive) => destructive,
                None => {
                    let message = format!("unknown tool: {name}");
                    let seq = self
                        .audit_denial(
                            id,
                            name,
                            "deny",
                            "unknown_tool",
                            arrival,
                            peer,
                            token_id,
                            args_summary,
                            resolution.counted.as_ref(),
                            resolution.carried.as_ref(),
                            &trace,
                            subject,
                        )
                        .await;
                    return (Err(CallFailure::Arguments(message)), seq);
                }
            },
        };

        // The policy grant is built here, beside the `Ctx` that borrows it, so the signed wire type
        // is never mistaken for the decision's narrow view of it.
        let policy = match caller {
            Caller::Owner => None,
            Caller::Granted { grant, .. } => Some(summrise_core::Grant::from(grant)),
            // The token record is the permission; the device's view of it is the same `Grant` shape
            // `authorize` already reads, without a signature to verify because the console's
            // authenticated channel carried it. The expiry is the console's to enforce: a token has
            // no console-side frame deadline, and the device has no clock for it.
            Caller::Console {
                scopes,
                allow_destructive,
                ..
            } => Some(summrise_core::Grant {
                tool_patterns: scopes.to_vec(),
                expires_at_ms: i64::MAX,
                auto_for_destructive: allow_destructive,
            }),
            // The verification pass already checked the signed facts. One synthesized grant feeds
            // the same `authorize` rules 2-4 every other credential uses; there is no second gate.
            Caller::Principal { principal, .. } => Some(summrise_core::Grant {
                tool_patterns: vec!["*".to_owned()],
                expires_at_ms: i64::try_from(principal.expires_at_ms).unwrap_or(i64::MAX),
                auto_for_destructive: principal.allow_destructive,
            }),
        };
        let context = match caller {
            Caller::Owner => Ctx {
                subject: Subject::Owner,
                grant: None,
                transport: arrival.transport(),
                approval: ApprovalState::NotRequired,
                now_ms,
            },
            Caller::Granted { grant, .. } => Ctx {
                subject: Subject::Key {
                    // `authorize` reads the grant, not this. The id is the honest name of the door
                    // the call came through, so a surface that renders the subject cannot report a
                    // mesh peer as the console.
                    id: arrival.as_str().to_owned(),
                    scopes: grant.tools.clone(),
                },
                grant: policy.as_ref(),
                transport: arrival.transport(),
                approval: ApprovalState::NotRequired,
                now_ms: now_ms.saturating_sub(CLOCK_SKEW_MS),
            },
            Caller::Console {
                token_id, scopes, ..
            } => Ctx {
                subject: Subject::Key {
                    id: (*token_id).to_owned(),
                    scopes: scopes.to_vec(),
                },
                grant: policy.as_ref(),
                transport: arrival.transport(),
                approval: ApprovalState::NotRequired,
                now_ms: now_ms.saturating_sub(CLOCK_SKEW_MS),
            },
            Caller::Principal { principal, .. } => Ctx {
                subject: Subject::Key {
                    id: principal.principal.clone(),
                    scopes: principal
                        .services
                        .as_ref()
                        .map(|services| {
                            services
                                .iter()
                                .map(|service| service.as_str().to_owned())
                                .collect()
                        })
                        .unwrap_or_default(),
                },
                grant: policy.as_ref(),
                transport: arrival.transport(),
                approval: ApprovalState::NotRequired,
                now_ms: now_ms.saturating_sub(CLOCK_SKEW_MS),
            },
        };
        let call = ToolCall::new(name.to_owned(), destructive);
        #[cfg(test)]
        record_authorize_call();
        match authorize(&context, &call) {
            Decision::Allow => {}
            Decision::Deny { reason } => {
                let detail = reason.to_string();
                let seq = self
                    .audit_denial(
                        id,
                        name,
                        "deny",
                        "denied",
                        arrival,
                        peer,
                        token_id,
                        args_summary,
                        resolution.counted.as_ref(),
                        resolution.carried.as_ref(),
                        &trace,
                        subject,
                    )
                    .await;
                return (Err(CallFailure::Denied(detail)), seq);
            }
            Decision::Ask { prompt } => {
                let seq = self
                    .audit_denial(
                        id,
                        name,
                        "ask",
                        "approval_required",
                        arrival,
                        peer,
                        token_id,
                        args_summary,
                        resolution.counted.as_ref(),
                        resolution.carried.as_ref(),
                        &trace,
                        subject,
                    )
                    .await;
                // Through the console there is no interactive approval yet, so the only way to
                // consent is the signature. Say that in the refusal rather than leaving the
                // operator with a prompt no surface can answer.
                let prompt = match caller {
                    Caller::Granted { .. } => format!(
                        "{prompt}; this grant did not consent to destructive tools, so mint a \
                         grant with allow_destructive=true"
                    ),
                    Caller::Console { .. } => format!(
                        "{prompt}; this token did not consent to destructive tools, so mark it \
                         allow_destructive"
                    ),
                    Caller::Principal { .. } => format!(
                        "{prompt}; this assertion did not consent to destructive tools, so mint \
                         one with allow_destructive=true"
                    ),
                    Caller::Owner => prompt,
                };
                return (Err(CallFailure::Approval(prompt)), seq);
            }
        }

        // The policy gate: a Required tool needs a working transaction of the right scope. The
        // refusal carries the resolved candidate and counts against it, exactly like an
        // authorization denial, so a call refused for its transaction is still in the receipt.
        let admitted = match self.admit_txn(name, &resolution, &holder) {
            Ok(admitted) => admitted,
            Err((kind, message)) => {
                let seq = self
                    .audit_denial(
                        id,
                        name,
                        "deny",
                        kind,
                        arrival,
                        peer,
                        token_id,
                        args_summary,
                        resolution.counted.as_ref(),
                        resolution.carried.as_ref(),
                        &trace,
                        subject,
                    )
                    .await;
                return (Err(CallFailure::Refused(message)), seq);
            }
        };
        // The gate's argument is not the tool's: the capability's parser never sees it. Required
        // calls carry it for the gate; exempt journal reads also strip an old console's stray tag.
        // `txn.commit`/`txn.abort` are neither, so their own record argument reaches the capability.
        if resolution.policy == TxnPolicy::Required
            || matches!(name, "journal.get" | "journal.read" | "journal.day")
        {
            arguments.remove(WORKING_TXN_ARG);
        }
        // The purpose `txn.begin`'s live event carries is the caller's claim; the capability's
        // answer holds the id and the snapshot, not the purpose. Capture it before dispatch.
        let purpose = (name == "txn.begin")
            .then(|| {
                arguments
                    .get("purpose")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .flatten();

        // I1: the authorization line is on disk before the capability can touch anything. If the
        // session is closed or the process stops between here and the `end` line, the begin line is
        // what the audit keeps; it says the call was allowed, not that it failed. An unwritable log
        // refuses the call before dispatch: no side effect runs without its authorization line.
        if !self
            .audit_begin(
                id,
                now_ms,
                name,
                "allow",
                arrival,
                peer,
                token_id,
                args_summary,
                resolution.carried.as_ref(),
                Some(trace.as_str()),
                resolution.policy == TxnPolicy::Bootstrap,
            )
            .await
        {
            if let Some(txn) = &admitted {
                self.txns.touch(txn, crate::http::now_ms());
                self.txns.record_refusal(txn);
            }
            let seq = self.publish_call_event(
                "call.denied",
                &trace,
                subject,
                json!({
                    "tool": name,
                    "door": arrival.as_str(),
                    "ok": false,
                    "reason": "audit_unwritable",
                    "txn": resolution.carried.as_ref().map(TxnId::as_str),
                    "row_kind": row_kind_name(RowKind::of_row(name, action.as_deref(), "call.denied")),
                }),
            );
            return (
                Err(CallFailure::Internal(
                    "the audit log is not writable; the capability was not run".to_owned(),
                )),
                seq,
            );
        }
        if let Some(txn) = &admitted {
            self.txns.touch(txn, crate::http::now_ms());
            self.txns.record_call(txn);
        }

        let session = admitted
            .as_ref()
            .and_then(|id| self.txns.get(id))
            .and_then(|txn| txn.session().map(|session| session.as_str().to_owned()));
        // The baseline key is the carried transaction's WORK session, never `session` above (the
        // terminal session). Keying by the terminal session would let one work session read another
        // work session's pre-write bytes; `work_session()` is the only identity that cannot cross.
        let work_session = admitted
            .as_ref()
            .and_then(|id| self.txns.get(id))
            .and_then(|txn| txn.work_session().map(|id| id.as_str().to_owned()));
        match self
            .invoke(name, arguments, &holder, session.clone(), work_session)
            .await
        {
            Ok(text) => {
                let facts = end_line_facts(name, &text);
                // A `txn.begin` mints its id during dispatch: its end line is the first row that
                // can carry it. Every other call already knows its transaction.
                let ended_txn = if name == "txn.begin" {
                    serde_json::from_str::<Value>(&text)
                        .ok()
                        .and_then(|answer| {
                            answer.get("txn").and_then(Value::as_str).map(TxnId::new)
                        })
                } else {
                    resolution.carried.clone()
                };
                self.audit_end(
                    id,
                    facts.ok,
                    facts.error_kind,
                    arrival,
                    peer,
                    token_id,
                    facts.outcome.as_deref(),
                    facts.run_id.as_deref(),
                    ended_txn.as_ref(),
                )
                .await;
                // The real transaction end path: a session-bound `txn.commit`/`txn.abort` closes
                // the broker contexts that session owns right here, not on a later browser call.
                if matches!(name, "txn.commit" | "txn.abort") {
                    close_browser_session_on_end(&self.browser, session.as_deref()).await;
                }
                let mut payload = json!({
                    "tool": name,
                    "door": arrival.as_str(),
                    "ok": facts.ok,
                    "txn": ended_txn.as_ref().map(TxnId::as_str),
                    "row_kind": row_kind_name(RowKind::of_row(name, action.as_deref(), "call.finished")),
                });
                // The same verdict the audit end line just wrote, from the same `end_line_facts`.
                // A closed-set name only: never an answer, argument, path or secret.
                if let Some(kind) = facts.error_kind {
                    payload["error_kind"] = json!(kind);
                }
                // The bounded outcome and run id come from the same facts the audit end line just
                // used, so a journal-only reader cannot invent either. `summarize_outcome` and
                // `run_id_of` are `runs.exec`-gated (the transaction state words are the one
                // exception already sourced there); no answer text is copied onto this row.
                if let Some(outcome) = facts.outcome {
                    payload["outcome"] = json!(outcome);
                }
                if let Some(run_id) = facts.run_id {
                    payload["run_id"] = json!(run_id);
                }
                if let Some(purpose) = purpose {
                    payload["purpose"] = json!(purpose);
                }
                if matches!(name, "txn.commit" | "txn.abort") {
                    if let Ok(receipt) = serde_json::from_str::<Value>(&text) {
                        payload["receipt"] = receipt;
                    }
                }
                let seq = self.publish_call_event("call.finished", &trace, subject, payload);
                (
                    Ok(CallToolResult::success(vec![ContentBlock::text(text)])),
                    seq,
                )
            }
            Err(ToolError::Declined {
                kind,
                message,
                data,
            }) => {
                if let Some(txn) = &admitted {
                    self.txns.touch(txn, crate::http::now_ms());
                    self.txns.record_failure(txn);
                }
                self.audit_end(
                    id,
                    false,
                    Some(kind),
                    arrival,
                    peer,
                    token_id,
                    None,
                    None,
                    resolution.carried.as_ref(),
                )
                .await;
                let seq = self.publish_call_event(
                    "call.denied",
                    &trace,
                    subject,
                    json!({
                        "tool": name,
                        "door": arrival.as_str(),
                        "ok": false,
                        "reason": kind,
                        "txn": resolution.carried.as_ref().map(TxnId::as_str),
                        "row_kind": row_kind_name(RowKind::of_row(name, action.as_deref(), "call.denied")),
                    }),
                );
                let failure = match data {
                    Some(data) => CallFailure::RefusedNamed(message, data),
                    None => CallFailure::Refused(message),
                };
                (Err(failure), seq)
            }
            Err(error) => {
                type FailureConstructor = fn(String) -> CallFailure;
                let (kind, message, data, failure): (
                    &'static str,
                    String,
                    Option<Value>,
                    FailureConstructor,
                ) = match error {
                    ToolError::Arguments(message) => {
                        ("arguments", message, None, CallFailure::Arguments)
                    }
                    ToolError::Refused(message) => ("refused", message, None, CallFailure::Refused),
                    ToolError::ExecutedFailure { message, data } => (
                        "executed_failure",
                        message,
                        Some(data),
                        CallFailure::Refused,
                    ),
                    ToolError::Internal(message) => {
                        ("internal", message, None, CallFailure::Internal)
                    }
                    ToolError::Declined { .. } => unreachable!("handled above"),
                };
                if let Some(txn) = &admitted {
                    self.txns.touch(txn, crate::http::now_ms());
                    self.txns.record_failure(txn);
                }
                self.audit_end(
                    id,
                    false,
                    Some(kind),
                    arrival,
                    peer,
                    token_id,
                    None,
                    None,
                    resolution.carried.as_ref(),
                )
                .await;
                let seq = self.publish_call_event(
                    "call.denied",
                    &trace,
                    subject,
                    json!({
                        "tool": name,
                        "door": arrival.as_str(),
                        "ok": false,
                        "reason": kind,
                        "txn": resolution.carried.as_ref().map(TxnId::as_str),
                        "row_kind": row_kind_name(RowKind::of_row(name, action.as_deref(), "call.denied")),
                    }),
                );
                let failure = match data {
                    Some(data) => CallFailure::RefusedNamed(message, data),
                    None => failure(message),
                };
                (Err(failure), seq)
            }
        }
    }

    /// The transaction a call would ride, resolved before `authorize` decides anything.
    ///
    /// This is a lookup, not a gate: `policy != Required` answers no transaction (except that
    /// `txn.commit`/`txn.abort` carry the record they name), and a Required call answers the
    /// explicit `txn` if it has one, else the named session's working transaction, else the
    /// caller's working device-scope transaction. Whether that candidate is usable is
    /// [`DeviceServer::admit_txn`]'s question.
    fn resolve_txn(
        &self,
        name: &str,
        arguments: &Map<String, Value>,
        holder: &Holder,
    ) -> Result<TxnResolution, (&'static str, String)> {
        let policy = registry::txn_policy(name).unwrap_or(TxnPolicy::Required);
        let session = registry::session_arg(name)
            .and_then(|argument| arguments.get(argument))
            .and_then(Value::as_str)
            .map(SessionRef::new);
        if policy != TxnPolicy::Required {
            // `txn.commit`/`txn.abort` name the record they end; the row is grouped under it even
            // though the call itself needs no transaction (or it could not end the one it ends).
            let carried = match name {
                "txn.commit" | "txn.abort" => arguments
                    .get(WORKING_TXN_ARG)
                    .and_then(Value::as_str)
                    .map(TxnId::new),
                _ => None,
            };
            return Ok(TxnResolution {
                policy,
                session,
                candidate: None,
                counted: None,
                carried,
            });
        }
        let explicit = match arguments.get(WORKING_TXN_ARG) {
            None | Some(Value::Null) => None,
            Some(Value::String(txn)) if !txn.is_empty() => Some(TxnId::new(txn)),
            Some(_) => {
                return Err((
                    "txn_unknown",
                    format!(
                        "{name}: txn_unknown: the `txn` argument must be a transaction id string"
                    ),
                ))
            }
        };
        let candidate = match explicit {
            Some(txn) => Some(txn),
            None => match &session {
                Some(session) => self
                    .txns
                    .working_on(session)
                    .or_else(|| self.txns.working_device_scope(holder)),
                None => self.txns.working_device_scope(holder),
            },
        };
        Ok(TxnResolution {
            policy,
            session,
            candidate: candidate.clone(),
            counted: candidate.clone(),
            carried: candidate,
        })
    }

    /// The policy gate: is the resolved candidate a working transaction of the right scope?
    ///
    /// A missing transaction is `txn_required` with the sentence that says how to fix it; an id
    /// the device does not hold is `txn_unknown`; an ended one `txn_ended`; a transaction of
    /// another session `txn_session_mismatch`; a device-scope one naming a session (or the reverse)
    /// `txn_scope_mismatch`.
    ///
    /// **A CLIENT CREDENTIAL MUST WORK INSIDE A SESSION (round 27).** For a token, a grant or a
    /// mesh peer a missing transaction is `session_required` rather than `txn_required`, and a
    /// device-scope transaction is refused even though the record exists and is working: only the
    /// console's operator, the panel and the install door may begin one. The other direction is the
    /// lawful path, so a session-bound transaction **is** admitted for a tool that names no session
    /// (`files.*`, `plugins.*`) — the session is the umbrella, and the tool need not name it.
    fn admit_txn(
        &self,
        name: &str,
        resolution: &TxnResolution,
        holder: &Holder,
    ) -> Result<Option<TxnId>, (&'static str, String)> {
        if resolution.policy != TxnPolicy::Required {
            return Ok(None);
        }
        let client = holder.kind.is_client_credential();
        let Some(id) = &resolution.candidate else {
            if client {
                return Err(("session_required", session_required(name)));
            }
            return Err((
                "txn_required",
                format!(
                    "{name}: txn_required: this machine call needs a working transaction: \
                     `txn.begin {{session, purpose}}` for work on a session, `txn.begin {{purpose}}` \
                     for work on the machine, then run the call or pass `txn`"
                ),
            ));
        };
        let Some(txn) = self.txns.get(id) else {
            return Err((
                "txn_unknown",
                format!("{name}: txn_unknown: no transaction with that id is open on this device"),
            ));
        };
        if !txn.is_working() {
            return Err((
                "txn_ended",
                format!("{name}: txn_ended: that transaction has ended; begin a new one"),
            ));
        }
        if client && txn.is_device_scope() {
            // A working device-scope record is still not this caller's to ride: the refusal names
            // the session the work belongs in, not the id it passed.
            return Err(("session_required", session_required(name)));
        }
        match txn.admits(resolution.session.as_ref()) {
            Ok(()) => Ok(Some(id.clone())),
            // A client's session-bound transaction is the umbrella for a tool that names no
            // session. The install door keeps its existing machine-call scope rule, except that
            // `browser.open` explicitly adopts the carried Session as the new tab's owner.
            Err(summrise_core::TxnError::ScopeMismatch)
                if (client || name == "browser.open")
                    && resolution.session.is_none()
                    && !txn.is_device_scope() =>
            {
                Ok(Some(id.clone()))
            }
            Err(summrise_core::TxnError::SessionMismatch) => Err((
                "txn_session_mismatch",
                format!(
                    "{name}: txn_session_mismatch: that transaction belongs to another session"
                ),
            )),
            Err(summrise_core::TxnError::ScopeMismatch) => Err((
                "txn_scope_mismatch",
                format!(
                    "{name}: txn_scope_mismatch: a session-bound call needs a session-bound \
                     transaction, and a machine call needs a device-scope one"
                ),
            )),
            Err(other) => Err((
                "txn_scope_mismatch",
                format!("{name}: txn_scope_mismatch: {other}"),
            )),
        }
    }

    /// Write the refusal pair, count it against the resolved transaction, and publish the denied
    /// half. One path for every denial before dispatch, so no branch can lose the transaction.
    #[allow(clippy::too_many_arguments)]
    async fn audit_denial(
        &self,
        id: u64,
        tool: &str,
        decision: &str,
        kind: &'static str,
        arrival: Arrival,
        peer: Option<&str>,
        token_id: Option<&str>,
        args: Option<&str>,
        counted: Option<&TxnId>,
        audit_txn: Option<&TxnId>,
        trace: &str,
        subject: Option<Value>,
    ) -> Option<u64> {
        let now_ms = crate::http::now_ms();
        if let Some(txn) = counted {
            self.txns.touch(txn, now_ms);
            self.txns.record_refusal(txn);
        }
        self.audit_begin(
            id,
            now_ms,
            tool,
            decision,
            arrival,
            peer,
            token_id,
            args,
            audit_txn,
            Some(trace),
            false,
        )
        .await;
        self.audit_end(
            id,
            false,
            Some(kind),
            arrival,
            peer,
            token_id,
            None,
            None,
            audit_txn,
        )
        .await;
        self.publish_call_event(
            "call.denied",
            trace,
            subject,
            json!({
                "tool": tool,
                "door": arrival.as_str(),
                "ok": false,
                "reason": kind,
                "txn": audit_txn.map(TxnId::as_str),
                "row_kind": row_kind_name(RowKind::of_row(tool, None, "call.denied")),
            }),
        )
    }

    async fn invoke(
        &self,
        name: &str,
        arguments: Map<String, Value>,
        holder: &Holder,
        session: Option<String>,
        work_session: Option<String>,
    ) -> Result<String, ToolError> {
        // **A CAPABILITY THAT DECLARES ITSELF IS ROUTED BY ITS MODULE (round 15).** The
        // declaration in `summrise_core::capabilities` is the one list; a capability that migrated
        // is dispatched here, before the legacy table, so its tools leave that table as they move.
        if crate::capabilities::owns(name) {
            let bus = self.bus();
            let ctx = crate::capabilities::Ctx {
                holder: holder.clone(),
                files_root: &self.files_root,
                files_shared_root: self.files_shared_root.as_deref(),
                memory: self.memory.as_ref(),
                terminal: self.terminal.as_ref(),
                txns: self.txns.as_ref(),
                browser: self.browser.as_ref(),
                session,
                work_session,
                baselines: self.baselines.as_ref(),
                monitor: &self.monitor,
                runs: &self.runs,
                forwards: &self.forwards,
                data_dir: self.store.data_dir(),
                supervised: self.supervised,
                restart: &self.restart,
                bus: bus.as_deref(),
                plugins: &self.plugins,
                store: &self.store,
                release_version: &self.release.version,
            };
            return crate::capabilities::call(name, arguments, &ctx).await;
        }
        self.dispatch_plugin(name, arguments).await
    }

    async fn dispatch_plugin(
        &self,
        name: &str,
        arguments: Map<String, Value>,
    ) -> Result<String, ToolError> {
        let Some((namespace, _)) = name.split_once('.') else {
            return Err(ToolError::Internal(format!(
                "{name} is in the registry but has no implementation"
            )));
        };
        if !self.plugins.is_running(namespace) {
            return Err(ToolError::Internal(format!(
                "{name} has no implementation: plugin {namespace} is not running"
            )));
        }
        match self.plugins.call(name, Value::Object(arguments)).await {
            Ok(text) => Ok(text),
            Err(error) => Err(ToolError::Refused(error.to_text())),
        }
    }
}

/// Why one call failed, in the shape each surface renders.
///
/// `Arguments` and `Internal` are protocol errors on both surfaces; `Denied` and `Approval` are the
/// two authorization answers, with the codes the console path shares with an operator's client;
/// `Refused` is a capability's answer and stays a tool-level `isError` result where MCP is spoken.
pub(crate) enum CallFailure {
    Arguments(String),
    Refused(String),
    /// A refusal that also names structured facts in the result's `structuredContent`.
    RefusedNamed(String, Value),
    Internal(String),
    Denied(String),
    Approval(String),
}

impl CallFailure {
    /// The JSON-RPC code an authorization or protocol error carries.
    fn code(&self) -> i32 {
        match self {
            CallFailure::Arguments(_) => ErrorCode::INVALID_PARAMS.0,
            CallFailure::Internal(_) => ErrorCode::INTERNAL_ERROR.0,
            CallFailure::Denied(_) => -32001,
            CallFailure::Approval(_) => -32002,
            CallFailure::Refused(_) | CallFailure::RefusedNamed(..) => ErrorCode::INTERNAL_ERROR.0,
        }
    }

    fn message(&self) -> &str {
        match self {
            CallFailure::Arguments(message)
            | CallFailure::Refused(message)
            | CallFailure::RefusedNamed(message, _)
            | CallFailure::Internal(message)
            | CallFailure::Denied(message)
            | CallFailure::Approval(message) => message,
        }
    }

    /// The rmcp error the loopback MCP surface returns.
    fn into_mcp_error(self) -> McpError {
        match self {
            CallFailure::Arguments(message) => McpError::invalid_params(message, None),
            CallFailure::Internal(message) => McpError::internal_error(message, None),
            CallFailure::Denied(message) => McpError::new(ErrorCode(-32001), message, None),
            CallFailure::Approval(prompt) => McpError::new(
                ErrorCode(-32002),
                format!("approval required: {prompt}"),
                None,
            ),
            CallFailure::Refused(message) | CallFailure::RefusedNamed(message, _) => {
                McpError::internal_error(message, None)
            }
        }
    }
}

/// A JSON-RPC 2.0 success answer.
fn jsonrpc_result(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

/// A JSON-RPC 2.0 error answer.
fn jsonrpc_error(id: Value, code: i32, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message },
    })
}

impl ServerHandler for DeviceServer {
    fn get_info(&self) -> ServerConfig {
        let mut tools_capability = ToolsCapability::default();
        // The registry is a compile-time table: the list cannot change while the process serves.
        tools_capability.list_changed = Some(false);

        let mut info = ServerConfig::default();
        // The negotiated initialize answer must name a revision that still has the
        // handshake; rmcp 3's default is the sessionless LATEST, so pin explicitly.
        info.protocol_version = ProtocolVersion::LATEST_WITH_INITIALIZE;
        info.instructions = Some(
            "Summrise device: files inside the device's files root, its append-only memory, \
             terminal sessions (local PTY or SSH), a headless browser, reachability monitors, one-shot
             command runs with a short history, and plugins that add tools under their own namespace."
                .into(),
        );
        info.capabilities = ServerCapabilities::builder()
            .enable_tools_with(tools_capability)
            .build();
        let mut server_info = Implementation::default();
        server_info.name = "summrise-device".into();
        server_info.title = Some("Summrise Device".into());
        server_info.version = env!("CARGO_PKG_VERSION").into();
        info.server_info = server_info;
        info
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        Ok(ListToolsResult::with_all_items(self.advertised_tools()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let name = request.name.as_ref().to_owned();
        let arguments = request.arguments.unwrap_or_default();
        match self.execute_call(&name, arguments, Caller::Owner).await {
            (Ok(result), _) => Ok(result.into()),
            (Err(CallFailure::Refused(message)), _) => {
                Ok(CallToolResult::error(vec![ContentBlock::text(message)]).into())
            }
            (Err(CallFailure::RefusedNamed(message, data)), _) => {
                let mut result = CallToolResult::error(vec![ContentBlock::text(message)]);
                result.structured_content = Some(data);
                Ok(result.into())
            }
            (Err(failure), _) => Err(failure.into_mcp_error()),
        }
    }
}

/// The registry tool a stable alias names, when it names exactly one.
///
/// `runs.exec` is advertised to harnesses as `runs_exec` as well, because a dot makes the
/// normalized model-facing name carry a hash. An exact registry name is never an alias
/// (`system.net_test` stays itself), and a flattened name two tools would share resolves to
/// neither: the caller's unknown-tool refusal is safer than a guess.
fn alias_target(name: &str) -> Option<&'static str> {
    if registry::tool(name).is_some() {
        return None;
    }
    let mut found = None;
    for capability in registry::CAPABILITIES {
        for tool in capability.tools {
            if tool.name == name || tool.name.replace('.', "_") != name {
                continue;
            }
            if found.is_some() {
                return None;
            }
            found = Some(tool.name);
        }
    }
    found
}

/// Every tool the registry declares, in registry order: the whole MCP surface.
fn registry_tools() -> Vec<Tool> {
    registry::CAPABILITIES
        .iter()
        .flat_map(|capability| capability.tools)
        .map(|definition| {
            let mut tool = Tool::default();
            tool.name = definition.name.into();
            tool.description = Some(definition.description.into());
            tool.input_schema = Arc::new(
                input_schema(definition)
                    .as_object()
                    .cloned()
                    .unwrap_or_default(),
            );
            // **THE DESTRUCTIVE FLAG IS PART OF WHAT A CLIENT IS TOLD, NOT JUST WHAT IT IS
            // AUTHORIZED BY.** `authorize` reads `registry::is_destructive(name)` and refuses a
            // token that did not consent; a client reading `tools/list` sees the same tool with no
            // hint at all, so its first knowledge of the flag is a refusal. The MCP annotations
            // carry it: `destructiveHint` true for the tools that change the machine, and
            // `readOnlyHint` for the ones that cannot. A plugin's tools already do this
            // (`advertised_tools`), which is what made the gap visible.
            let mut annotations = ToolAnnotations::default();
            annotations.destructive_hint = Some(definition.destructive);
            annotations.read_only_hint = Some(!definition.destructive);
            tool.annotations = Some(annotations);
            tool
        })
        .collect()
}

impl DeviceServer {
    /// The catalogue: the registry's tools in registry order, then every running plugin's tools,
    /// sorted by namespace and then tool name (the host guarantees the order).
    ///
    /// A plugin that is not `Running` contributes nothing, so a crashed plugin's tools leave
    /// `tools/list` at once, as the spec's lifecycle says. Built-in tools keep the registry's schema;
    /// a plugin tool carries the schema and annotation hints the plugin advertised.
    fn advertised_tools(&self) -> Vec<Tool> {
        let mut tools = registry_tools();
        for view in self.plugins.tools() {
            let mut tool = Tool::default();
            tool.name = view.name.into();
            tool.title = view.title;
            tool.description = view.description.map(Into::into);
            // A plugin tool is `Required` too (no registry policy row means the gate's default),
            // so its advertised schema names the override the gate accepts and strips.
            let mut plugin_schema = view.input_schema.as_object().cloned().unwrap_or_default();
            if let Some(properties) = plugin_schema
                .entry("properties")
                .or_insert_with(|| json!({}))
                .as_object_mut()
            {
                properties.insert(
                    WORKING_TXN_ARG.to_owned(),
                    json!({
                        "type": "string",
                        "description": TXN_ARG_DESCRIPTION
                    }),
                );
            }
            tool.input_schema = Arc::new(plugin_schema);
            let mut annotations = ToolAnnotations::default();
            annotations.read_only_hint = view.read_only;
            annotations.destructive_hint = view.destructive_hint;
            annotations.idempotent_hint = view.idempotent;
            annotations.open_world_hint = view.open_world;
            tool.annotations = Some(annotations);
            tools.push(tool);
        }
        tools
    }

    /// The destructive fact for one of a running plugin's tools, or `None` when no running plugin
    /// advertises it. `None` is a denial, exactly as it is for a name outside the registry.
    ///
    /// The plugin's annotations are hints, never an authorization: `destructiveHint` decides, and a
    /// tool that omits it is destructive by MCP's default. `readOnlyHint` is deliberately not
    /// consulted — a self-report must never lower the flag that asks for destructive consent.
    fn plugin_tool_destructive(&self, name: &str) -> Option<bool> {
        self.plugins
            .tools()
            .into_iter()
            .find(|tool| tool.name == name)
            .map(|tool| tool.destructive_hint.unwrap_or(true))
    }
}

/// The input schema for one registry tool, as the wire advertises it.
///
/// Keyed by the registry's name and never by a list of its own: a tool the registry does not declare
/// is never asked for a schema, and a declared tool with no entry gets the empty object schema
/// rather than disappearing from the list.
fn input_schema(definition: &ToolDef) -> Value {
    with_working_txn_arg(
        definition.name,
        (definition
            .schema
            .expect("every declared tool has a schema beside it"))(),
    )
}

/// The transaction override every `Required` tool's advertised schema names.
///
/// The gate reads `txn` from the arguments and strips it before the capability's parser, but the
/// schema said `additionalProperties: false` and never listed it: a client validating its own
/// arguments against the advertised schema would not learn that it may override inheritance. The
/// property is the surface's, not any capability's declaration, so it is added here — and it is
/// deliberately not `required`: an inherited transaction needs no argument.
///
/// **A CLIENT MUST PASS IT ON A CALL THAT NAMES NO SESSION (round 27).** The property is the one
/// sentence a client reads about this argument, so it says the rule: work is session-bound, a
/// session's transaction is inherited by the calls that name that session, and a call that names
/// none takes its id here.
///
/// The sentence is written once because it is served once per tool: it is the largest repeated
/// string in `tools/list`, so a copy per call site is both a context cost and a chance to drift.
const TXN_ARG_DESCRIPTION: &str = "The transaction this call rides, overriding the session's or caller's: working, of the right scope. A client credential's work is session-bound: begin it with txn.begin {session, purpose} in a terminal.create session and pass it on calls that name no session; a different named session is a mismatch. Console operator, panel and install door may ride a device-scope one.";

fn with_working_txn_arg(name: &str, mut schema: Value) -> Value {
    if registry::txn_policy(name) != Some(TxnPolicy::Required) {
        return schema;
    }
    if let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) {
        properties.insert(
            WORKING_TXN_ARG.to_owned(),
            json!({
                "type": "string",
                "description": TXN_ARG_DESCRIPTION
            }),
        );
    }
    schema
}

pub(crate) enum ToolError {
    Arguments(String),
    Refused(String),
    /// A child process ran and returned a nonzero, timed-out or unavailable exit status. It keeps
    /// the client's tool-error envelope while the existing audit error kind records execution.
    ExecutedFailure {
        message: String,
        data: Value,
    },
    /// A typed refusal: the kind is a closed name the audit row and the live event both carry, so a
    /// reader groups a decline without parsing the sentence. The transaction gate uses it for
    /// `txn_required`/`txn_unknown`/…; a capability uses it for a rule of its own
    /// (`not_goal_writer`, `txn_already_open`, `txn_unknown` on a commit).
    Declined {
        kind: &'static str,
        message: String,
        /// Structured facts the refusal names, when the client needs them to act: a taken
        /// transaction slot names the open record (`{"txn", "purpose"}`), so a console that
        /// restarted can adopt or end it instead of being locked out by an id it cannot learn.
        data: Option<Value>,
    },
    Internal(String),
}

/// Parse a call's arguments, naming the argument schema rather than echoing a value.
///
/// **A REFUSAL THAT CANNOT NAME THE FIELD TEACHES THE CALLER NOTHING (the ninety-first list).** Measured
/// 2026-11-11 on the live console's own audit: **8 of 102 failures in 1,000 lines were the same mistake** —
/// `runs.exec`'s schema declares `timeout_ms`, the caller sent `timeoutMs`, and the answer was *"the arguments
/// do not match the tool's input schema"*. The refusal is correct and unhelpful: a client that invented a key
/// from the camelCase tools around it has no way to learn WHICH of six keys was wrong, so it retries the same
/// call. A sentence that names the schema is a sentence that says "one of these is wrong".
///
/// The field name is safe to name; the VALUE is not. `serde_json` writes three shapes that carry the key and
/// never a value — `unknown field \`X\`, expected one of …`, `missing field \`X\``, and
/// `invalid type: string, expected …` (which names the type, not the bytes) — and this rule KEEPS those three
/// and DROPS everything else, because a `DataError` on a nested type can quote a value (`invalid value: string
/// "SENTINELVALUE"`). The categories that are not about a field keep their sentence.
pub(crate) fn parse<T: DeserializeOwned>(
    arguments: Map<String, Value>,
    tool: &str,
) -> Result<T, ToolError> {
    serde_json::from_value(Value::Object(arguments)).map_err(|error| {
        let reason = match error.classify() {
            serde_json::error::Category::Data => {
                // `serde_json`'s message is the only place the key exists. Naming it is safe by
                // construction: every message this layer passes takes its key from the SCHEMA and its
                // (absent) value text from nowhere.
                let named = named_field(&error);
                match named {
                    Some(field) => format!("the argument `{field}` is not what this tool takes"),
                    // A `DataError` this rule cannot pin to a key may quote a value, so it falls back
                    // to the category sentence — the same words as before, and never a value.
                    None => "the arguments do not match the tool's input schema".to_owned(),
                }
            }
            serde_json::error::Category::Syntax => "the arguments are not valid JSON".to_owned(),
            serde_json::error::Category::Eof => "the arguments are incomplete JSON".to_owned(),
            serde_json::error::Category::Io => "the arguments could not be read".to_owned(),
        };
        ToolError::Arguments(format!("{tool}: {reason}"))
    })
}

#[cfg(test)]
mod refusal_tests {
    use super::*;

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

/// The field `serde_json` named, when it named one — and never anything else in its message.
///
/// The three shapes this accepts are the three `serde` writes WITHOUT a value: an unknown key, a missing key,
/// and a wrong TYPE (which names the type it wanted, not the bytes it got).
fn named_field(error: &serde_json::Error) -> Option<String> {
    let message = error.to_string();
    let quoted = |marker: &str| -> Option<String> {
        let rest = message.strip_prefix(marker)?;
        let rest = rest.strip_prefix('`')?;
        rest.split('`').next().map(str::to_owned)
    };
    if let Some(field) = quoted("unknown field ") {
        return Some(field);
    }
    if let Some(field) = quoted("missing field ") {
        return Some(field);
    }
    // `invalid type: <the type found>, expected <the type wanted>` — a type, not a value. The message
    // continues with the position ("at line 1 column 12"), which is not the field's name; the guard is
    // that the whole tail is a TYPE word.
    let rest = message.strip_prefix("invalid type: ")?;
    let found = rest.split(',').next()?.trim();
    if found.contains('"') || found.contains('(') || found.contains('{') {
        return None;
    }
    // `invalid type: string, expected u64` names no key at all, so it cannot help a caller; what it CAN
    // honestly say is what the schema wanted, which the caller can compare with what it sent.
    Some(format!(
        "(expected {})",
        rest.split("expected ").nth(1)?.trim()
    ))
}

/// Refuse the serial framing fields on a kind that has no serial line.
///
/// Ignoring them would make `{"kind":"pty","baud":9600}` look like a successful create while the
/// caller believes it configured something; every kind-specific field is checked rather than
/// silently dropped.
/// A capability error as the tool-level refusal the client sees.
/// Parse the session id a client sent back, refusing a spelling this device never mints.
///
/// The id is not echoed in the refusal for the same reason no other argument value is: a client can
/// put anything in the field, and the response must not become a reflection.
/// One `begin` line: the authorization decision was made and the capability is about to run.
#[derive(Serialize)]
struct AuditBegin<'a> {
    id: u64,
    ts_ms: i64,
    event: &'static str,
    tool: &'a str,
    decision: &'a str,
    transport: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    peer: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    token_id: Option<&'a str>,
    /// A redacted, length-capped summary of what the call asked for (the command for `runs.exec`).
    /// Never a credential: `summarize_args` scrubs by key name and by value shape before this field
    /// is built, and the journal is a file an operator reads, not a place to keep secrets.
    #[serde(skip_serializing_if = "Option::is_none")]
    args: Option<&'a str>,
    /// The transaction this call rides; absent when it rides none. A reader groups on this field,
    /// never on an argument.
    #[serde(skip_serializing_if = "Option::is_none")]
    txn: Option<&'a str>,
    /// The wire alias of `trace.call`: the per-call join key shared by this begin and its end.
    /// Additive only — omitted entirely when the caller minted none, so every legacy reader sees
    /// the exact line it saw before this field existed.
    #[serde(skip_serializing_if = "Option::is_none")]
    call: Option<&'a str>,
    /// `Some(true)` on the one call that makes a transaction possible (`terminal.create`; a browser
    /// page is not a session a transaction binds to, so `browser.open` is `Required`), so a reader
    /// can tell an exemption from a missing id.
    #[serde(skip_serializing_if = "Option::is_none")]
    bootstrap: Option<bool>,
    /// The closed reason a call was refused before dispatch; absent on every row that ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    refused: Option<&'a str>,
}

/// One `end` line: the call returned. `error_kind` is a closed set of names, never a message and
/// never an argument value.
#[derive(Serialize)]
struct AuditEnd<'a> {
    id: u64,
    ts_ms: i64,
    event: &'static str,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error_kind: Option<&'a str>,
    transport: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    peer: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    token_id: Option<&'a str>,
    /// The outcome in one line: an exit code, a state, or the first words of the answer. Capped by
    /// `summarize_outcome`, so a chatty tool cannot turn the audit into its own log.
    #[serde(skip_serializing_if = "Option::is_none")]
    outcome: Option<&'a str>,
    /// The run `runs.exec` produced. An id is not a value: it lets the transcript's expand read the
    /// full command line and the exit facts from the runs history while the audit still holds no
    /// argument values.
    #[serde(skip_serializing_if = "Option::is_none")]
    run_id: Option<&'a str>,
    /// The transaction this call rode, when it rode one. Spelled on the `end` line too, so a
    /// reader never has to pair the halves to learn it.
    #[serde(skip_serializing_if = "Option::is_none")]
    txn: Option<&'a str>,
}

/// The append-only event log at `<data>/events.jsonl`.
///
/// Two lines per call: `begin` is written before dispatch, `end` after. Each line is one
/// `write_all` on an append handle while this lock is held, so two sessions cannot interleave halves
/// of a line. It is also the lock `terminal` takes when it writes `state.sessions`: the
/// session table and the side-effect record have one writer, so a create's row and its audit line
/// cannot be reordered by a concurrent close.
///
/// A failed write goes to stderr and never fails the call: after dispatch the capability
/// has already run, and a lost audit line must not turn a completed side effect into a request the
/// client retries.
///
/// The file is capped at [`AUDIT_MAX_BYTES`]. When the next line would cross the cap, the current
/// file is renamed to `events.1.jsonl` (replacing any previous `.1`) and a new `events.jsonl`
/// starts. One generation is kept, so disk use is at most about twice the cap; lines older than the
/// previous generation are discarded by design. If rotation fails, the line is still appended: a
/// growing audit is a worse warning than a missing one. A failed `begin` returns `false` and the
/// caller refuses the call; a failed `end` is reported and the call still returns, because after
/// dispatch the capability has already run.
pub(crate) struct Audit {
    path: PathBuf,
    rotated: PathBuf,
    max_bytes: u64,
    next_id: AtomicU64,
    append: Arc<tokio::sync::Mutex<()>>,
}

impl Audit {
    pub(crate) fn new(data: &Path) -> Audit {
        Audit::with_cap(data.join("events.jsonl"), AUDIT_MAX_BYTES)
    }

    fn with_cap(path: PathBuf, max_bytes: u64) -> Audit {
        Audit {
            rotated: path.with_extension("1.jsonl"),
            path,
            max_bytes,
            next_id: AtomicU64::new(1),
            append: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    /// The lock a capability that writes the state document shares with this log.
    fn write_lock(&self) -> Arc<tokio::sync::Mutex<()>> {
        Arc::clone(&self.append)
    }

    pub(crate) fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    /// Append one entry ingress row - the entry's only audit line for a relayed call.
    ///
    /// The row's schema lives in [`crate::entry::audit`]; this is the narrow sink because the
    /// append handle and the rotation are private to this module. It is deliberately not a
    /// `begin`/`end` pair: the entry is not the decision point, so there is no decision to open or
    /// close, and the row carries no `decision` field at all.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) async fn record_entry_route(
        &self,
        row: &crate::entry::audit::EntryRouteRow<'_>,
    ) -> bool {
        self.append_line(row).await
    }

    /// Legacy spelling. Callers outside the MCP dispatch keep this signature and their
    /// byte-identical begin line: no `call` key is written when none was minted.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn begin(
        &self,
        id: u64,
        ts_ms: i64,
        tool: &str,
        decision: &str,
        arrival: Arrival,
        peer: Option<&str>,
        token_id: Option<&str>,
        args: Option<&str>,
        txn: Option<&str>,
        bootstrap: bool,
    ) -> bool {
        self.begin_traced(
            id, ts_ms, tool, decision, arrival, peer, token_id, args, txn, None, bootstrap,
        )
        .await
    }

    /// The ops crosswalk spelling: one extra optional `call` join key on the begin line. It is
    /// `skip_serializing_if = None`, so adding it cannot break a reader of the old ten-field line.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn begin_traced(
        &self,
        id: u64,
        ts_ms: i64,
        tool: &str,
        decision: &str,
        arrival: Arrival,
        peer: Option<&str>,
        token_id: Option<&str>,
        args: Option<&str>,
        txn: Option<&str>,
        call: Option<&str>,
        bootstrap: bool,
    ) -> bool {
        self.append_line(&AuditBegin {
            id,
            ts_ms,
            event: "begin",
            tool: audit_tool(tool),
            decision,
            transport: arrival.as_str(),
            peer,
            token_id,
            args,
            txn,
            call,
            bootstrap: bootstrap.then_some(true),
            refused: None,
        })
        .await
    }

    /// One begin row for a call that was refused before it ran: the closed reason is recorded and
    /// there is no end row, because nothing was dispatched.
    pub(crate) async fn begin_refused(
        &self,
        tool: &str,
        reason: &'static str,
        arrival: Arrival,
        peer: Option<&str>,
        call: Option<&str>,
    ) -> bool {
        self.append_line(&AuditBegin {
            id: self.next_id(),
            ts_ms: crate::http::now_ms(),
            event: "begin",
            tool: audit_tool(tool),
            decision: "refuse",
            transport: arrival.as_str(),
            peer,
            token_id: None,
            args: None,
            txn: None,
            call,
            bootstrap: None,
            refused: Some(reason),
        })
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn end(
        &self,
        id: u64,
        ts_ms: i64,
        ok: bool,
        error_kind: Option<&str>,
        arrival: Arrival,
        peer: Option<&str>,
        token_id: Option<&str>,
        outcome: Option<&str>,
        run_id: Option<&str>,
        txn: Option<&str>,
    ) {
        let _written = self
            .append_line(&AuditEnd {
                id,
                ts_ms,
                event: "end",
                ok,
                error_kind,
                run_id,
                transport: arrival.as_str(),
                peer,
                token_id,
                outcome,
                txn,
            })
            .await;
    }

    async fn append_line<T: Serialize>(&self, entry: &T) -> bool {
        let mut line = match serde_json::to_string(entry) {
            Ok(line) => line,
            Err(error) => {
                eprintln!("summrise-device: could not serialize an audit line: {error}");
                return false;
            }
        };
        line.push('\n');

        let _writing = self.append.lock().await;
        if let Some(parent) = self.path.parent() {
            if let Err(error) = tokio::fs::create_dir_all(parent).await {
                eprintln!(
                    "summrise-device: could not create the audit directory {}: {error}",
                    parent.display()
                );
                return false;
            }
        }
        if let Err(error) = self.rotate_if_needed(line.len() as u64).await {
            eprintln!(
                "summrise-device: could not rotate {}: {error}",
                self.path.display()
            );
        }
        let result = async {
            let mut file = tokio::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.path)
                .await?;
            file.write_all(line.as_bytes()).await?;
            // `tokio::fs::File::write_all` returns once the bytes are in its blocking task's
            // buffer, not once the OS write has completed. `flush` waits for that operation, so an
            // awaited `begin` really is a line on the file before dispatch can run.
            file.flush().await
        }
        .await;
        if let Err(error) = result {
            eprintln!(
                "summrise-device: could not append to {}: {error}",
                self.path.display()
            );
            return false;
        }
        true
    }

    async fn rotate_if_needed(&self, incoming: u64) -> std::io::Result<()> {
        let current = match tokio::fs::metadata(&self.path).await {
            Ok(metadata) => metadata.len(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        if current == 0 || current.saturating_add(incoming) <= self.max_bytes {
            return Ok(());
        }

        match tokio::fs::remove_file(&self.rotated).await {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        tokio::fs::rename(&self.path, &self.rotated).await
    }
}

// At most [`MAX_AUDIT_TOOL_BYTES`] of a tool name, cut on a character boundary.
//
// The registry's names are short; only an unknown name can be long. Truncating it keeps one audit
// line bounded, which is what makes the file cap meaningful.

/// How much of a call's arguments the audit keeps. The line is read by an operator scanning a
/// timeline; a megabyte of JSON there is noise, and the full arguments are not the audit's job.
const ARGS_SUMMARY_MAX: usize = 200;
/// How much of an answer the `end` line keeps. Same reason, stricter: this is one glance.
const OUTCOME_SUMMARY_MAX: usize = 160;

/// One line of what a call asked for, with credentials removed.
///
/// Two scrubs, because either alone leaks: a key NAMED like a credential (`token`, `password`,
/// `authorization`) has its value replaced whatever it looks like, and a VALUE shaped like one
/// (`srm_…`, `sk-…`, `ghp_…`, a PEM header) is replaced whatever its key is called. The cap is on
/// characters, not bytes, so a multi-byte command cannot be cut mid-character.
pub(crate) fn summarize_args(
    tool: &str,
    args: &serde_json::Map<String, serde_json::Value>,
) -> Option<String> {
    if matches!(tool, "browser.open" | "browser.navigate") {
        let url = args.get("url").and_then(|value| value.as_str())?;
        let url = scrub_browser_url(url)?;
        return Some(cap_chars(&format!("url={url}"), ARGS_SUMMARY_MAX));
    }
    // THE AUDIT DOES NOT STORE ARGUMENT VALUES, and that rule is older than this field
    // (`the_audit_never_records_an_argument_value`). One exception is worth its risk: the command
    // line of `runs.exec`, because a transcript that says "ran a command" and not which command
    // answers nothing. Every other tool keeps the old silence — their arguments are payload
    // (memory text, file bodies), not an operation an operator can read at a glance.
    // **A GOAL'S ACTION IS PART OF THE FACT; ITS TEXT IS NOT.** Task 4's divider needs to know
    // whether the claim was set or cleared, and the row must never carry the sentence a client
    // wrote about itself. `terminal.goal` is the one terminal tool whose summary is more than the
    // session id.
    if tool == "terminal.goal" {
        let session = args.get("id").and_then(|value| value.as_str())?;
        let action = args
            .get("action")
            .and_then(|value| value.as_str())
            .unwrap_or("unknown");
        return Some(cap_chars(
            &format!("session={session} action={action}"),
            ARGS_SUMMARY_MAX,
        ));
    }
    // The purpose is the transaction's claim, and the audit is the only record that survives a
    // restart or a reap: an orphan group that cannot show what the work was for is a blank block.
    if tool == "txn.begin" {
        let purpose = args.get("purpose").and_then(|value| value.as_str())?;
        return Some(cap_chars(&format!("purpose={purpose}"), ARGS_SUMMARY_MAX));
    }
    // An abort's reason is the same kind of claim, recorded under the id the row carries.
    if tool == "txn.abort" {
        let reason = args.get("reason").and_then(|value| value.as_str())?;
        return Some(cap_chars(&format!("reason={reason}"), ARGS_SUMMARY_MAX));
    }
    // A WRITE'S PATH IS THE OPERATION FACT, NOT ITS PAYLOAD. A row that only says "wrote a file"
    // cannot answer "what changed" — the one question that makes the row worth keeping, and the
    // same fact the panel's diff control needs. The path is already visible in the panel Files
    // list, so naming it here reveals no new fact; the raw bytes never enter the audit, and the
    // optional host `root` is never echoed. The audit-no-values rule is unchanged for every payload
    // argument and for every other File tool (`files.read`, `files.list`, `files.mkdir` stay mute).
    // Only a bounded, normalized relative path survives: host paths, `..` climbs, control bytes,
    // whitespace and over-cap names are refused rather than echoed or truncated into a false name.
    if tool == "files.write" {
        let raw = args.get("path").and_then(|value| value.as_str())?;
        let path = scrub_write_path(raw)?;
        return Some(cap_chars(&format!("path={path}"), ARGS_SUMMARY_MAX));
    }
    if tool.starts_with("terminal.") {
        let session = args
            .get("session_id")
            .or_else(|| args.get("id"))
            .and_then(|value| value.as_str())?;
        return Some(cap_chars(&format!("session={session}"), ARGS_SUMMARY_MAX));
    }
    if tool != "runs.exec" {
        return None;
    }
    let command = args.get("command").and_then(|value| value.as_str())?;
    Some(cap_chars(
        &format!("command={}", scrub_command(command)),
        ARGS_SUMMARY_MAX,
    ))
}

/// A Browser URL safe to keep in the audit: scheme, host, optional port and path only.
/// Invalid or hostless URLs are not echoed at all; their payload may itself be private.
fn scrub_browser_url(raw: &str) -> Option<String> {
    let mut url = reqwest::Url::parse(raw).ok()?;
    url.host_str()?;
    url.set_query(None);
    url.set_fragment(None);
    let _ = url.set_username("");
    let _ = url.set_password(None);
    Some(url.to_string())
}

/// A `files.write` path safe to keep in the audit: normalized, relative, printable and bounded.
///
/// The panel lifts `path=` out of whitespace-split args, so whitespace would cut the summary in two
/// there; control bytes must not reach a JSONL line at all. Traversal and host spellings are refused
/// on every host — a Windows drive or UNC path is a host path even when this build is Unix. An
/// over-cap name is refused, not capped: a prefix that names no file is worse than no summary.
fn scrub_write_path(raw: &str) -> Option<String> {
    const MAX_PATH_CHARS: usize = ARGS_SUMMARY_MAX - "path=".len();
    if raw.is_empty()
        || raw.chars().count() > MAX_PATH_CHARS
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    let bytes = raw.as_bytes();
    if raw.starts_with('/')
        || raw.starts_with('\\')
        || (bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic())
    {
        return None;
    }
    let parts = raw
        .split(['/', '\\'])
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>();
    if parts.is_empty() || parts.contains(&"..") {
        return None;
    }
    Some(parts.join("/"))
}

/// Remove the shapes a credential takes inside a command line. Key-name scrubbing does not reach
/// here — the command is ONE string — so the shapes are matched where they sit: a token with a
/// known prefix, an `Authorization: Bearer` pair, and `name=value` for credential-ish names.
fn scrub_command(command: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut hide_next = false;
    for word in command.split_whitespace() {
        let lower = word.to_ascii_lowercase();
        if hide_next {
            out.push("***".to_owned());
            hide_next = false;
            continue;
        }
        if ["srm_", "sk-", "ghp_", "xoxb-", "akia"]
            .iter()
            .any(|prefix| lower.starts_with(prefix))
        {
            out.push("***".to_owned());
            continue;
        }
        if lower == "bearer" {
            out.push(word.to_owned());
            hide_next = true;
            continue;
        }
        if let Some((name, _value)) = word.split_once('=') {
            let name = name.to_ascii_lowercase();
            if [
                "token",
                "secret",
                "password",
                "passwd",
                "apikey",
                "api_key",
                "authorization",
            ]
            .iter()
            .any(|needle| name.contains(needle))
            {
                out.push(format!("{name}=***"));
                continue;
            }
        }
        if lower.ends_with("token") || lower.ends_with("secret") || lower.ends_with("password") {
            out.push(word.to_owned());
            hide_next = true;
            continue;
        }
        out.push(word.to_owned());
    }
    out.join(" ")
}

/// A replay of an unknown or failed run observed no exit code of its own: its end line is a
/// non-success, and the verdict reads only the answer's own `state`. It invents nothing.
///
/// `runs.status` is deliberately excluded: its answer names the run the client asked about, and
/// claiming that id on the status call's end line would be a second, false run-id claim.
fn end_line_verdict(tool: &str, text: &str) -> (bool, Option<&'static str>) {
    if tool != "runs.exec" {
        return (true, None);
    }
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        // An answer we cannot read cannot confirm a run's result. Never call it a success.
        return (false, Some("unknown_result"));
    };
    match value.get("state").and_then(Value::as_str) {
        Some("unknown") => (false, Some("unknown_result")),
        Some("failed" | "timed_out" | "signalled" | "cancelled") => (false, Some("run_failed")),
        _ => (true, None),
    }
}

/// The one set of end-line facts the audit `end` line and the `call.finished` journal row both
/// derive from. Because there is a single extraction, a journal-only reader cannot disagree with
/// the audit about whether a call actually succeeded. `error_kind` is a closed-set name, never a
/// message; `outcome` and `run_id` are only ever produced by their `runs.exec`-gated helpers.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct EndLineFacts {
    pub ok: bool,
    pub error_kind: Option<&'static str>,
    pub outcome: Option<String>,
    pub run_id: Option<String>,
}

/// Derive every end-line field from one successful tool answer: each helper is called exactly once.
/// A non-success verdict (a replay of an unknown or failed run, or an unreadable answer) observed no
/// exit code of its own, so its state word is suppressed rather than written as an outcome.
pub(crate) fn end_line_facts(tool: &str, text: &str) -> EndLineFacts {
    let (ok, error_kind) = end_line_verdict(tool, text);
    let outcome = summarize_outcome(tool, text).filter(|_| ok);
    let run_id = run_id_of(tool, text);
    EndLineFacts {
        ok,
        error_kind,
        outcome,
        run_id,
    }
}

/// One line of what the call returned: the exit code when the answer carries one, the state when it
/// says that instead, and otherwise the first words of the text.
/// The run id a `runs.exec` answer names, for the end line's `run_id`.
fn run_id_of(tool: &str, text: &str) -> Option<String> {
    if tool != "runs.exec" {
        return None;
    }
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let id = value.get("id")?.as_str()?;
    Some(cap_chars(id, 64))
}

fn summarize_outcome(tool: &str, text: &str) -> Option<String> {
    // A transaction's declaration is what the end line must carry for an orphan group: `started`
    // when it began, `committed`/`aborted` when it ended (the receipt's own state, not a word the
    // caller asks us to write).
    if tool.starts_with("txn.") {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(text) {
            if let Some(state) = value.get("state").and_then(|state| state.as_str()) {
                return Some(cap_chars(state, OUTCOME_SUMMARY_MAX));
            }
            if value.get("txn").is_some() {
                return Some("started".to_owned());
            }
        }
        return None;
    }
    // THE END LINE IS AS SENSITIVE AS THE BEGIN LINE. Only `runs.exec` reports an outcome here: its
    // answer is a run record (exit code, state). Every other tool's answer can be payload — a file's
    // text, a memory entry — and copying its first line into the audit would put that payload back
    // into the file the audit test forbids.
    if tool != "runs.exec" {
        return None;
    }
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(text) {
        if let Some(code) = value.get("exit_code").and_then(|code| code.as_i64()) {
            return Some(format!("exit {code}"));
        }
        if let Some(state) = value.get("state").and_then(|state| state.as_str()) {
            return Some(cap_chars(state, OUTCOME_SUMMARY_MAX));
        }
    }
    let first = text.lines().next().unwrap_or("").trim();
    Some(cap_chars(first, OUTCOME_SUMMARY_MAX))
}

fn cap_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn audit_tool(tool: &str) -> &str {
    if tool.len() <= MAX_AUDIT_TOOL_BYTES {
        return tool;
    }
    let mut end = MAX_AUDIT_TOOL_BYTES;
    while !tool.is_char_boundary(end) {
        end -= 1;
    }
    &tool[..end]
}

/// The keys [`forward_row`] serves, read from it rather than restated.
///
/// **THE TEST MUST NOT BUILD ITS OWN EXPECTED LIST.** A test that typed the nine names would go green
/// on the day a tenth was added to the `json!` and nobody updated it — which is the failure the test
/// exists to catch. Calling the same function means the answer and the assertion share one source.
#[cfg(test)]
fn forward_list_keys() -> Vec<String> {
    crate::capabilities::forward::forward_row(crate::capabilities::forward::ForwardState::default())
        .as_object()
        .map(|object| object.keys().cloned().collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{alias_target, Call, CallFailure, Caller};
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;
    // The PTY tests are Unix (or Linux) only, and they are the only users of these on Windows.
    #[cfg(unix)]
    use std::time::{Duration, Instant};

    use axum::body::Body;
    use axum::http::{header, Request, StatusCode};
    use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
    use serde_json::{json, Value};
    use tokio::net::TcpListener;
    use tower::ServiceExt;

    use base64::Engine as _;

    use summrise_core::{Holder, SessionRef, TxnState, CAPABILITIES};

    use super::BASE64;

    // The Device fixture's browser field is compiled on every target; only the Chrome-launching
    // round-trip test below is Linux-only.
    use crate::capabilities::browser;
    use crate::capabilities::{monitor, runs, terminal};
    use crate::config::Config;
    use crate::store::Store;
    use crate::test_support::TempDir;

    use super::{
        forward_list_keys, input_schema, registry_tools, with_working_txn_arg, MAX_BODY_BYTES,
        MAX_FILE_BYTES, WORKING_TXN_ARG,
    };
    use crate::capabilities::forward::ForwardState;

    const TOKEN: [u8; 32] = [0x6b; 32];

    fn token_hex() -> String {
        TOKEN.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// A running device on an ephemeral loopback port, with the real router (token gate included).
    struct Device {
        mcp_url: String,
        config: Config,
        browser: Arc<browser::BrowserRegistry>,
        _dir: TempDir,
        _server: tokio::task::JoinHandle<()>,
    }

    async fn start(label: &str) -> Device {
        start_with_limits(label, terminal::Limits::default()).await
    }

    async fn start_with_shared(label: &str) -> Device {
        start_with_limits_and_shared(label, terminal::Limits::default(), true).await
    }

    async fn start_with_limits(label: &str, limits: terminal::Limits) -> Device {
        start_with_limits_and_shared(label, limits, false).await
    }

    async fn start_with_limits_and_shared(
        label: &str,
        limits: terminal::Limits,
        shared: bool,
    ) -> Device {
        let dir = TempDir::new(label);
        let install = dir.join("install");
        let data = dir.join("data");
        let files_root = dir.join("workspace");
        let files_shared_root = shared.then(|| dir.join("shared"));
        for path in [&install, &data, &files_root] {
            fs::create_dir_all(path).expect("the fixture directory is creatable");
        }
        if let Some(shared) = &files_shared_root {
            fs::create_dir_all(shared).expect("the shared fixture directory is creatable");
        }
        let token_file = dir.join("token");
        fs::write(&token_file, token_hex()).expect("the token fixture is written");

        let config = Config {
            install,
            data,
            port: 0,
            token_file,
            files_root,
            files_shared_root,
            release_version: None,
            release_sha: None,
            release_channel: None,
            supervised: false,
            console_url: None,
            console_token_file: None,
            console_allow_plaintext: false,
            mesh_broker: None,
            mesh_relay: None,
            mesh_stun: None,
            mesh_broker_pin: None,
            mesh_broker_pin_next: None,
            mesh_broker_allow_insecure: false,
            entry: crate::entry::EntryConfig::default(),
        };
        let store = Store::new(&config.install, &config.data, config.release());
        let (app, browser) = crate::http::router_with_limits(&config, store, limits);
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback listener");
        let address = listener.local_addr().expect("the bound address");
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        Device {
            mcp_url: format!("http://{address}/mcp"),
            config,
            browser,
            _dir: dir,
            _server: server,
        }
    }

    /// The smallest streamable-HTTP MCP client this test needs: one JSON-RPC message per POST,
    /// the session id from `initialize`, SSE framing read as the server sends it.
    ///
    /// **A CLIENT THAT FOLLOWS THE CONTRACT.** Every `Required` call needs a working transaction,
    /// so [`Client::call`] mints the one a real client must mint: a session-bound transaction the
    /// first time a call names a session, and a device-scope one the first time a call names none.
    /// Both are begun through the tool surface, so both are audit rows, and the id is passed
    /// explicitly (the direct `/mcp` door is `install`, which has no device-scope slot). A test that
    /// exercises a refusal uses [`Client::call_raw`], which sends exactly the arguments it was
    /// given — the device is the thing under test there.
    struct Client {
        http: reqwest::Client,
        url: String,
        token: Option<String>,
        session: Option<String>,
        protocol_version: Option<String>,
        next_id: u64,
        /// The session-bound transactions this client has begun, by session id.
        session_txns: std::collections::HashMap<String, String>,
        /// The device-scope transaction this client has begun, when it needed one.
        device_txn: Option<String>,
    }

    impl Client {
        fn with_token(device: &Device, token: Option<String>) -> Client {
            Client {
                http: reqwest::Client::new(),
                url: device.mcp_url.clone(),
                token,
                session: None,
                protocol_version: None,
                next_id: 1,
                session_txns: std::collections::HashMap::new(),
                device_txn: None,
            }
        }

        fn authorized(device: &Device) -> Client {
            Client::with_token(device, Some(token_hex()))
        }

        async fn try_post(&self, body: Value) -> reqwest::Result<reqwest::Response> {
            let mut request = self
                .http
                .post(&self.url)
                .header(CONTENT_TYPE, "application/json")
                .header(ACCEPT, "application/json, text/event-stream")
                .body(body.to_string());
            if let Some(token) = &self.token {
                request = request.header(AUTHORIZATION, format!("Bearer {token}"));
            }
            if let Some(session) = &self.session {
                request = request.header("mcp-session-id", session);
            }
            if let Some(version) = &self.protocol_version {
                request = request.header("mcp-protocol-version", version);
            }
            request.send().await
        }

        async fn post(&self, body: Value) -> reqwest::Response {
            self.try_post(body).await.expect("the MCP server answers")
        }

        async fn initialize(&mut self) -> Value {
            let id = self.take_id();
            let response = self
                .post(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": "initialize",
                    "params": {
                        "protocolVersion": "2025-06-18",
                        "capabilities": {},
                        "clientInfo": { "name": "device-test", "version": "0.1.0" }
                    }
                }))
                .await;
            assert_eq!(response.status(), 200, "the handshake is answered");
            let session = response
                .headers()
                .get("mcp-session-id")
                .expect("initialize binds a session")
                .to_str()
                .expect("the session id is ASCII")
                .to_owned();
            let message = message_json(response).await;
            self.session = Some(session);
            self.protocol_version = message["result"]["protocolVersion"]
                .as_str()
                .map(str::to_owned);

            let initialized = self
                .post(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
                .await;
            assert_eq!(
                initialized.status(),
                202,
                "the initialized notification is accepted"
            );

            message
        }

        async fn request(&mut self, method: &str, params: Value) -> reqwest::Response {
            let id = self.take_id();
            self.post(json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": method,
                "params": params
            }))
            .await
        }

        /// One tool call as a client that follows the transaction contract.
        ///
        /// A `Required` tool gets a working transaction of the scope its arguments name: a
        /// session-bound one for a call that names a session, a device-scope one for a call that
        /// names none. The transaction is begun through the tool surface the first time it is
        /// needed, so the audit holds its `txn.begin` row, and its id is passed explicitly.
        async fn call(&mut self, name: &str, mut arguments: Value) -> Value {
            let policy = summrise_core::registry::txn_policy(name);
            if policy == Some(summrise_core::TxnPolicy::Required) {
                let session = summrise_core::registry::session_arg(name)
                    .and_then(|argument| arguments.get(argument))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let txn = match session {
                    Some(session) => match self.session_txns.get(&session).cloned() {
                        Some(txn) => txn,
                        None => {
                            let opened = self
                                .call_raw(
                                    "txn.begin",
                                    json!({ "session": session, "purpose": "test harness work" }),
                                )
                                .await;
                            let txn = txn_id_of(&opened);
                            self.session_txns.insert(session, txn.clone());
                            txn
                        }
                    },
                    None => match self.device_txn.clone() {
                        Some(txn) => txn,
                        None => {
                            let opened = self
                                .call_raw(
                                    "txn.begin",
                                    json!({ "purpose": "test harness machine work" }),
                                )
                                .await;
                            let txn = txn_id_of(&opened);
                            self.device_txn = Some(txn.clone());
                            txn
                        }
                    },
                };
                arguments["txn"] = json!(txn);
            }
            self.call_raw(name, arguments).await
        }

        /// One tool call with exactly the arguments given: the raw client a refusal test uses.
        async fn call_raw(&mut self, name: &str, arguments: Value) -> Value {
            let response = self
                .request(
                    "tools/call",
                    json!({ "name": name, "arguments": arguments }),
                )
                .await;
            assert_eq!(response.status(), 200, "a tool call is answered");
            message_json(response).await
        }

        fn take_id(&mut self) -> u64 {
            let id = self.next_id;
            self.next_id += 1;
            id
        }
    }

    async fn message_json(response: reqwest::Response) -> Value {
        let body = response.text().await.expect("the SSE body is readable");
        let data = body
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .map(str::trim)
            .rfind(|data| !data.is_empty())
            .unwrap_or_else(|| panic!("no JSON-RPC message in {body:?}"));
        serde_json::from_str(data).expect("the SSE data is JSON")
    }

    fn text_of(message: &Value) -> &str {
        message["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("a text result: {message}"))
    }

    /// The transaction id a successful `txn.begin` answered.
    fn txn_id_of(message: &Value) -> String {
        assert_eq!(message["result"]["isError"], false, "{message}");
        let answer: Value = serde_json::from_str(text_of(message)).expect("begin answers JSON");
        answer["txn"]
            .as_str()
            .unwrap_or_else(|| panic!("txn.begin answers an id: {answer}"))
            .to_owned()
    }

    /// The JSON body a successful tool call answered.
    fn json_of(message: &Value) -> Value {
        serde_json::from_str(text_of(message)).unwrap_or_else(|error| {
            panic!("the tool's text is JSON ({error}): {:?}", text_of(message))
        })
    }

    /// The audit lines written under one config's data directory.
    fn audit_lines_of(config: &crate::config::Config) -> Vec<Value> {
        match fs::read_to_string(config.data.join("events.jsonl")) {
            Ok(contents) => contents
                .lines()
                .map(|line| serde_json::from_str(line).expect("an audit line is JSON"))
                .collect(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => panic!("the audit log is readable: {error}"),
        }
    }

    fn audit_lines(device: &Device) -> Vec<Value> {
        let path = device.config.data.join("events.jsonl");
        match fs::read_to_string(&path) {
            Ok(contents) => contents
                .lines()
                .map(|line| serde_json::from_str(line).expect("an audit line is JSON"))
                .collect(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => panic!("the audit log is readable: {error}"),
        }
    }

    #[test]
    fn every_registry_tool_is_advertised_with_its_description_and_a_schema() {
        let tools = registry_tools();

        let registry: Vec<&str> = CAPABILITIES
            .iter()
            .flat_map(|capability| capability.tools)
            .map(|tool| tool.name)
            .collect();
        let advertised: Vec<&str> = tools.iter().map(|tool| tool.name.as_ref()).collect();
        assert_eq!(
            advertised, registry,
            "tools/list is a reading of the registry, in its order"
        );

        for tool in &tools {
            assert!(
                tool.description
                    .as_deref()
                    .is_some_and(|text| !text.is_empty()),
                "{} has no description",
                tool.name
            );
            assert_eq!(
                tool.input_schema["type"], "object",
                "{}'s input schema is an object",
                tool.name
            );
            assert!(
                tool.input_schema["properties"].is_object(),
                "{}'s input schema names its arguments",
                tool.name
            );
        }

        let schema = |name: &str| {
            tools
                .iter()
                .find(|tool| tool.name == name)
                .unwrap_or_else(|| panic!("{name} is advertised"))
                .input_schema
                .clone()
        };
        assert_eq!(schema("files.read")["required"], json!(["path"]));
        assert_eq!(
            schema("files.write")["required"],
            json!(["path", "content"]),
            "a write needs both the destination and its bytes"
        );
        assert_eq!(
            schema("files.mkdir")["required"],
            json!(["path"]),
            "a mkdir names the one directory it creates"
        );
        assert_eq!(schema("files.list")["required"], json!(["path"]));
        let restart_schema = schema("host.restart");
        assert_eq!(
            restart_schema["type"], "object",
            "a restart takes no arguments"
        );
        assert_eq!(
            restart_schema["additionalProperties"],
            json!(false),
            "a restart takes no arguments"
        );
        assert!(
            restart_schema["properties"]
                .as_object()
                .is_some_and(|properties| properties.keys().all(|name| name == WORKING_TXN_ARG)),
            "a restart's only advertised argument is the surface's transaction override: {restart_schema:?}"
        );
        assert_eq!(schema("memory.append")["required"], json!(["text"]));
        assert_eq!(
            schema("memory.append")["properties"]["tags"]["type"],
            "array"
        );
        assert_eq!(
            schema("memory.append")["properties"]["text"]["minLength"],
            1,
            "an empty text is not a fact to remember"
        );
        assert!(
            schema("memory.append")["properties"]["text"]["description"]
                .as_str()
                .is_some_and(|description| description.contains("empty")),
            "the append schema says an empty text is refused"
        );
        assert_eq!(
            schema("memory.update")["required"],
            json!(["id", "text", "tags"]),
            "an update names the entry and the whole replacement"
        );
        assert_eq!(
            schema("memory.update")["properties"]["tags"]["type"],
            "array",
            "an update carries the complete tag list, not a patch"
        );
        assert_eq!(
            schema("memory.update")["properties"]["text"]["minLength"],
            1,
            "an empty text cannot clear an entry, because a delete is how it is retired"
        );
        assert!(
            schema("memory.update")["properties"]["text"]["description"]
                .as_str()
                .is_some_and(|description| description.contains("empty")),
            "the update schema says an empty text is refused"
        );
        assert_eq!(
            schema("memory.delete")["required"],
            json!(["id"]),
            "a delete names the one entry it retires"
        );
        assert_eq!(
            schema("memory.search")["required"],
            json!(["query"]),
            "memory.search's limit is optional"
        );
        assert_eq!(
            schema("memory.search")["properties"]["limit"]["type"],
            "integer"
        );
        // A create names the kind it starts; the size and shell are optional, because the
        // capability supplies the platform defaults.
        assert_eq!(
            schema("terminal.create")["required"],
            json!(["kind"]),
            "terminal.create names the kind of session it starts"
        );
        assert_eq!(
            schema("terminal.create")["properties"]["kind"]["enum"],
            json!(["pty", "ssh", "serial"]),
            "every session kind is on the wire"
        );
        assert_eq!(
            schema("terminal.create")["properties"]["shell"]["type"],
            "string"
        );
        assert_eq!(
            schema("terminal.create")["properties"]["goal"]["type"],
            "string",
            "a create may declare what the session is for"
        );
        assert_eq!(
            schema("terminal.create")["properties"]["port"]["oneOf"],
            json!([
                {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 65535,
                    "description": "For kind ssh: the server's TCP port."
                },
                {
                    "type": "string",
                    "minLength": 1,
                    "description": "For kind serial: the OS port path, e.g. COM3 on Windows or /dev/ttyUSB0 on Unix. The capability never enumerates or guesses a port."
                }
            ]),
            "ssh names a TCP port by number and serial names an OS path by string"
        );
        for field in ["baud", "parity", "data_bits", "stop_bits"] {
            assert!(
                schema("terminal.create")["properties"][field].is_object(),
                "kind serial's framing field {field} is on the wire"
            );
        }
        assert_eq!(
            schema("terminal.write")["required"],
            json!(["id", "data"]),
            "a write names its session and its bytes"
        );
        assert_eq!(
            schema("terminal.read")["required"],
            json!(["id"]),
            "terminal.read's cursor is optional (0 means the retained output)"
        );
        assert_eq!(
            schema("terminal.read")["properties"]["cursor"]["type"],
            "integer"
        );
        assert_eq!(
            schema("terminal.read")["properties"]["limit"]["type"],
            "integer",
            "terminal.read can page its retained tail"
        );
        assert_eq!(
            schema("terminal.read")["properties"]["limit"]["minimum"],
            1,
            "a page of zero bytes would never advance a paging client"
        );
        assert!(
            schema("terminal.read")["properties"]["limit"]["description"]
                .as_str()
                .is_some_and(|text| text.contains("cursor")),
            "the limit's description says the returned cursor advances"
        );
        assert_eq!(
            schema("terminal.resize")["required"],
            json!(["id", "rows", "cols"])
        );
        assert_eq!(schema("terminal.close")["required"], json!(["id"]));
        assert_eq!(
            schema("terminal.list")["properties"],
            json!({}),
            "a list has no arguments"
        );
        assert_eq!(
            schema("terminal.goal")["required"],
            json!(["id", "action"]),
            "a goal call names the session and what to do"
        );
        assert_eq!(
            schema("terminal.goal")["properties"]["action"]["enum"],
            json!(["set", "clear"]),
            "the goal has exactly two actions"
        );
        assert_eq!(
            schema("terminal.goal")["properties"]["goal"]["type"],
            "string",
            "set names the sentence it writes"
        );
        assert_eq!(
            schema("txn.begin")["required"],
            json!(["purpose"]),
            "a transaction names what it is for"
        );
        assert_eq!(
            schema("txn.begin")["properties"]["session"]["type"],
            json!("string"),
            "a begin binds to a session, or names none for the machine"
        );
        assert_eq!(
            schema("txn.begin")["properties"]["goal"]["type"],
            json!("string"),
            "a session-bound begin may write the session's goal"
        );
        assert_eq!(
            schema("txn.commit")["required"],
            json!(["txn"]),
            "an ending names the record it ends"
        );
        assert_eq!(
            schema("txn.abort")["properties"]["reason"]["type"],
            json!("string")
        );
        assert_eq!(
            schema("browser.open")["required"],
            json!(["url"]),
            "an open names the URL it loads"
        );
        assert_eq!(
            schema("browser.navigate")["required"],
            json!(["target", "url"])
        );
        assert_eq!(
            schema("browser.eval")["required"],
            json!(["target", "expression"]),
            "an evaluation names both the tab and the expression"
        );
        assert_eq!(schema("browser.screenshot")["required"], json!(["target"]));
        assert_eq!(schema("browser.close")["required"], json!(["target"]));
        assert_eq!(
            schema("browser.list")["properties"],
            json!({}),
            "a list has no arguments"
        );
        assert!(
            schema("browser.shutdown")["properties"]
                .as_object()
                .is_some_and(|properties| properties.keys().all(|name| name == WORKING_TXN_ARG)),
            "a shutdown's only advertised argument is the surface's transaction override"
        );
        assert_eq!(
            schema("monitor.add")["required"],
            json!(["kind", "host", "port", "interval_ms"]),
            "an add names what to probe and how often"
        );
        assert_eq!(
            schema("monitor.add")["properties"]["kind"]["enum"],
            json!(["tcp", "http"]),
            "the only probe kinds are tcp and http"
        );
        assert_eq!(
            schema("monitor.add")["properties"]["interval_ms"]["minimum"],
            monitor::MIN_INTERVAL_MS,
            "the schema states the capability's minimum interval"
        );
        assert_eq!(
            schema("monitor.list")["properties"],
            json!({}),
            "a list has no arguments"
        );
        for name in ["monitor.remove", "monitor.probe", "monitor.status"] {
            assert_eq!(
                schema(name)["required"],
                json!(["id"]),
                "{name} names its target"
            );
        }
        assert_eq!(
            schema("runs.exec")["required"],
            json!(["command"]),
            "a run names the program; every other field has a default"
        );
        assert_eq!(
            schema("runs.exec")["properties"]["timeout_ms"]["maximum"],
            runs::MAX_TIMEOUT_MS,
            "the schema states the capability's maximum timeout"
        );
        assert_eq!(
            schema("runs.exec")["properties"]["shell"]["type"],
            "boolean",
            "shell is the explicit opt-in to shell parsing"
        );
        assert_eq!(
            schema("runs.list")["properties"]["limit"]["maximum"],
            runs::MAX_LIST_LIMIT,
            "the schema states the history list's cap"
        );
        assert_eq!(schema("runs.get")["required"], json!(["id"]));
        assert_eq!(
            schema("state.get")["properties"],
            json!({}),
            "state.get takes no arguments: the device reads its own document"
        );
    }

    #[tokio::test]
    async fn initialize_negotiates_the_protocol_version() {
        let device = start("mcp-initialize").await;
        let mut client = Client::authorized(&device);

        let message = client.initialize().await;

        assert_eq!(
            message["result"]["protocolVersion"], "2025-06-18",
            "a version this server knows is the version it answers: {message}"
        );
        assert_eq!(message["result"]["serverInfo"]["name"], "summrise-device");
        assert_eq!(
            message["result"]["serverInfo"]["version"],
            env!("CARGO_PKG_VERSION")
        );
        assert!(
            message["result"]["capabilities"]["tools"].is_object(),
            "the server advertises tools: {message}"
        );
        assert_eq!(
            message["result"]["capabilities"]["tools"]["listChanged"], false,
            "the registry does not change while the process serves"
        );
    }

    #[tokio::test]
    async fn the_forward_tools_add_list_and_remove_a_rule() {
        let device = start("mcp-forward").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;

        // A rule whose target is on loopback and whose `via` is this device's own sshd is too much
        // machinery for a wire test; binding a port that cannot exist is not one. What the wire
        // test owns is the SHAPE: the tool exists, takes four fields, persists, lists and removes.
        let added = client
            .call(
                "forward.add",
                json!({
                    "name": "wire",
                    "listen": "127.0.0.1:18899",
                    "target": "127.0.0.1:18898",
                    "via": "zss@127.0.0.1:22",
                    "auth": { "kind": "password", "password": "wire-test" }
                }),
            )
            .await;
        assert!(added["error"].is_null(), "forward.add is accepted: {added}");
        let added: Value = serde_json::from_str(text_of(&added)).expect("the answer is JSON");
        assert_eq!(added["name"], "wire");

        let listed = client.call("forward.list", json!({})).await;
        let listed: Value = serde_json::from_str(text_of(&listed)).expect("the answer is JSON");
        let rows = listed
            .as_array()
            .unwrap_or_else(|| panic!("forward.list answers rows: {listed}"));
        assert_eq!(rows.len(), 1, "one rule is configured: {listed}");
        assert_eq!(rows[0]["name"], "wire");
        assert_eq!(rows[0]["listen"], "127.0.0.1:18899");
        // A rule whose `via` has no saved credential cannot reach anything, and the row SAYS so
        // rather than showing an unbound listener with no explanation.
        assert!(
            rows[0]["last_error"].as_str().is_some() || rows[0]["listening"] == true,
            "the row reports what happened: {listed}"
        );

        let removed = client
            .call("forward.remove", json!({ "name": "wire" }))
            .await;
        assert_eq!(text_of(&removed), "{\"removed\":true}", "it was configured");
        let after = client.call("forward.list", json!({})).await;
        assert_eq!(text_of(&after), "[]", "{after}");
    }

    #[tokio::test]
    async fn the_tools_that_write_the_forward_table_are_the_destructive_ones() {
        // The registry is the single source of this fact for both surfaces: the console's catalogue
        // and the device's authorization read the same table.
        for tool in ["forward.add", "forward.remove"] {
            assert_eq!(
                summrise_core::registry::is_destructive(tool),
                Some(true),
                "{tool} writes a listening socket and a stored credential"
            );
        }
        assert_eq!(
            summrise_core::registry::is_destructive("forward.list"),
            Some(false),
            "a read changes nothing"
        );

        // AND THE WIRE AGREES: every tool the device serves reports the flag it was authorized by.
        let device = start("mcp-forward-destructive").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;
        let list = message_json(client.request("tools/list", json!({})).await).await;
        let tools = list["result"]["tools"]
            .as_array()
            .unwrap_or_else(|| panic!("tools/list answers tools: {list}"));
        for tool in tools {
            let name = tool["name"].as_str().unwrap_or_default();
            if name.starts_with("forward.") {
                let expected = summrise_core::registry::is_destructive(name);
                assert_eq!(
                    tool["annotations"]["destructiveHint"].as_bool(),
                    expected,
                    "{name} is annotated with the flag it is authorized by: {tool}"
                );
            }
        }
    }

    #[tokio::test]
    async fn the_tool_list_is_exactly_the_registrys_tools() {
        let device = start("mcp-tools-list").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;

        let response = client.request("tools/list", json!({})).await;
        assert_eq!(response.status(), 200);
        let message = message_json(response).await;
        let tools = message["result"]["tools"]
            .as_array()
            .unwrap_or_else(|| panic!("tools/list answers tools: {message}"));

        let names: Vec<&str> = tools
            .iter()
            .map(|tool| tool["name"].as_str().expect("a tool name"))
            .collect();
        assert_eq!(
            names,
            [
                "files.read",
                "files.write",
                "files.mkdir",
                "files.list",
                "memory.append",
                "memory.update",
                "memory.delete",
                "memory.search",
                "memory.list",
                "memory.export",
                "terminal.create",
                "terminal.write",
                "terminal.read",
                "terminal.resize",
                "terminal.close",
                "terminal.list",
                "terminal.goal",
                "terminal.screen",
                "browser.list",
                "browser.open",
                "browser.navigate",
                "browser.eval",
                "browser.screenshot",
                "browser.cast",
                "browser.close",
                "browser.shutdown",
                "monitor.add",
                "monitor.remove",
                "monitor.list",
                "monitor.probe",
                "monitor.status",
                "runs.exec",
                "runs.list",
                "runs.get",
                "runs.status",
                "system.process_list",
                "system.process_kill",
                "system.net_test",
                "host.facts",
                "host.restart",
                "screen.capture",
                "forward.add",
                "forward.remove",
                "forward.list",
                "state.get",
                "journal.get",
                "journal.read",
                "journal.day",
                "plugins.list",
                "plugins.inspect",
                "plugins.add",
                "plugins.remove",
                "plugins.restart",
                "plugins.logs",
                "txn.begin",
                "txn.commit",
                "txn.abort",
            ],
            "the wire surface is the registry's surface"
        );
        for tool in tools {
            let name = tool["name"].as_str().expect("a tool name");
            let declared =
                summrise_core::registry::tool(name).expect("the tool is in the registry");
            assert_eq!(
                tool["description"], declared.description,
                "{name}'s description is the registry's sentence, not a second copy"
            );
            assert_eq!(tool["inputSchema"]["type"], "object", "{tool}");
        }
    }

    // T6's real-wire witness is nested under capabilities::runs so the plan's
    // `capabilities::runs` filter selects it alongside the existing run tests.
    mod capabilities {
        mod runs {
            use super::super::*;
            use summrise_core::capabilities::runs::LIMITATION_SENTENCES;

            #[tokio::test]
            async fn the_runs_exec_description_on_the_wire_carries_the_limit_sentences() {
                let device = start("mcp-runs-limit-wire").await;
                let mut client = Client::authorized(&device);
                client.initialize().await;

                let response = client.request("tools/list", json!({})).await;
                assert_eq!(response.status(), 200);
                let message = message_json(response).await;
                let tools = message["result"]["tools"]
                    .as_array()
                    .unwrap_or_else(|| panic!("tools/list answers tools: {message}"));
                let exec = tools
                    .iter()
                    .find(|tool| tool["name"] == "runs.exec")
                    .expect("runs.exec is served");
                let description = exec["description"]
                    .as_str()
                    .expect("runs.exec has a description");

                // The four sentences T2 assigns to the exec description.
                for sentence in [
                    LIMITATION_SENTENCES[0],
                    LIMITATION_SENTENCES[1],
                    LIMITATION_SENTENCES[4],
                    LIMITATION_SENTENCES[5],
                ] {
                    assert!(
                        description.contains(sentence),
                        "runs.exec wire description is missing: {sentence}"
                    );
                }

                assert_eq!(
                    exec["annotations"]["destructiveHint"].as_bool(),
                    Some(true),
                    "runs.exec stays destructive on the wire: {exec}"
                );

                let properties = exec["inputSchema"]["properties"]
                    .as_object()
                    .expect("the exec schema has properties");
                let mut keys = properties.keys().cloned().collect::<Vec<_>>();
                keys.sort();

                // The declared keys, plus the pre-existing wire-level transaction override
                // that `with_working_txn_arg` injects for Required-policy tools. Nothing else
                // (in particular no limitation key) may appear in the advertised schema.
                let declared = summrise_core::registry::tool("runs.exec")
                    .expect("runs.exec is declared")
                    .schema
                    .expect("runs.exec has a schema")();
                let mut expected = declared["properties"]
                    .as_object()
                    .expect("the declared schema has properties")
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>();
                if summrise_core::registry::txn_policy("runs.exec")
                    == Some(summrise_core::registry::TxnPolicy::Required)
                {
                    expected.push(summrise_core::registry::WORKING_TXN_ARG.to_owned());
                }
                expected.sort();
                assert_eq!(
                    keys, expected,
                    "the disclosure adds no schema property: {exec}"
                );

                let guide = summrise_core::registry::guide();
                assert!(
                    guide.contains(LIMITATION_SENTENCES[0]),
                    "the guide carries the accepted limitation"
                );
                assert!(
                    guide.contains(LIMITATION_SENTENCES[4]),
                    "the guide carries the dedupe limitation"
                );
            }
        }
    }

    #[tokio::test]
    async fn state_get_returns_the_document_and_health_over_mcp() {
        let device = start("mcp-state-get").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;

        let reply = client.call("state.get", json!({})).await;

        assert!(reply.get("error").is_none(), "{reply}");
        assert_eq!(reply["result"]["isError"], false, "{reply}");
        let document: Value =
            serde_json::from_str(text_of(&reply)).expect("state.get returns one JSON document");
        assert_eq!(
            document["state"]["schema"],
            summrise_core::SCHEMA_VERSION,
            "the state half is the document /api/state would answer: {document}"
        );
        assert_eq!(
            document["state"]["install"]["dir"],
            device.config.install.display().to_string()
        );
        assert_eq!(document["health"]["status"], "ok");
        assert_eq!(
            document["health"]["version"],
            env!("CARGO_PKG_VERSION"),
            "health names the release this process was started as"
        );
        assert_eq!(
            document["health"]["pid"].as_u64(),
            Some(u64::from(std::process::id()))
        );
        assert_eq!(
            document["health"]["poisoned"], false,
            "a readable document is not poisoned: {document}"
        );
        let events = document["events"]
            .as_array()
            .unwrap_or_else(|| panic!("state.get answers an event tail: {document}"));
        assert_eq!(
            events.len(),
            1,
            "this call is audited before it runs, so it is the quiet device's only event: {document}"
        );
        assert_eq!(events[0]["event"], "begin", "{document}");
        assert_eq!(events[0]["tool"], "state.get", "{document}");
    }

    #[tokio::test]
    async fn the_dispatch_seam_is_one_path_for_every_door() {
        let (server, _config, _bus, _dir) = journaled_server("mcp-dispatch-seam");
        let answer = server
            .dispatch(Call {
                tool: "state.get",
                arguments: serde_json::Map::new(),
                caller: Caller::Owner,
            })
            .await;
        assert!(answer.outcome.is_ok(), "the seam runs the capability");
        assert!(
            answer.journal_seq.is_some(),
            "the call is a journal row, whichever door parsed it"
        );

        let refused = server
            .dispatch(Call {
                tool: "no.such.tool",
                arguments: serde_json::Map::new(),
                caller: Caller::Owner,
            })
            .await;
        assert!(
            matches!(refused.outcome, Err(CallFailure::Arguments(_))),
            "policy runs at the seam, before any capability"
        );
        assert!(refused.journal_seq.is_some(), "the refusal is still a row");

        let grant = grant_for(&["host.facts"]);
        let granted = server
            .dispatch(Call {
                tool: "host.facts",
                arguments: serde_json::Map::new(),
                caller: Caller::Granted {
                    grant: &grant,
                    arrival: super::Arrival::Mesh,
                    peer: Some("peer-seam"),
                    trace: Some("seam-mesh"),
                },
            })
            .await;
        assert!(
            granted.outcome.is_ok(),
            "a granted mesh door runs the same seam"
        );
        assert!(
            granted.journal_seq.is_some(),
            "the mesh door is still one row"
        );
    }

    /// A live grant covering exactly `tools`, for the doors that carry one.
    fn grant_for(tools: &[&str]) -> summrise_core::grant::Grant {
        summrise_core::grant::Grant {
            device_id: "ab".repeat(32),
            tools: tools.iter().map(|tool| (*tool).to_owned()).collect(),
            expires_at_ms: (crate::http::now_ms() + 60_000) as u64,
            allow_destructive: false,
            nonce: String::new(),
            grant_epoch: 0,
        }
    }

    /// The four doors a call can arrive through in this process, one caller each: the install-token
    /// owner (loopback), a grant through the console, the same grant from a mesh peer, and a
    /// console token. The last column is the trace the console minted, or `None` for the owner,
    /// whose trace this device mints itself.
    fn door_callers<'a>(
        grant: &'a summrise_core::grant::Grant,
        scopes: &'a [String],
    ) -> [(&'static str, Caller<'a>, &'static str, Option<&'static str>); 4] {
        [
            ("owner", Caller::Owner, "loopback", None),
            (
                "grant-console",
                Caller::Granted {
                    grant,
                    arrival: super::Arrival::Console,
                    peer: None,
                    trace: Some("console-grant-1"),
                },
                "console",
                Some("console-grant-1"),
            ),
            (
                "grant-mesh",
                Caller::Granted {
                    grant,
                    arrival: super::Arrival::Mesh,
                    peer: Some("peer-1"),
                    trace: Some("mesh-grant-1"),
                },
                "mesh",
                Some("mesh-grant-1"),
            ),
            (
                "console-token",
                Caller::Console {
                    token_id: "tok-1",
                    scopes,
                    allow_destructive: false,
                    arrival: super::Arrival::Console,
                    trace: Some("console-token-1"),
                },
                "console",
                Some("console-token-1"),
            ),
        ]
    }

    #[tokio::test]
    async fn every_door_is_one_policy_pass_and_one_call_record() {
        let (server, config, bus, _dir) = journaled_server("mcp-one-pair-per-door");
        let grant = grant_for(&["state.get"]);
        let scopes = ["state.get".to_owned()];

        for (label, caller, door, trace) in door_callers(&grant, &scopes) {
            let journal_before = journal_of(&bus).len();
            let audit_before = audit_lines_of(&config).len();

            let answer = server
                .dispatch(Call {
                    tool: "state.get",
                    arguments: serde_json::Map::new(),
                    caller,
                })
                .await;

            assert!(answer.outcome.is_ok(), "{label}: the allowed call runs");
            assert!(answer.journal_seq.is_some(), "{label}: the call has a row");

            let journal = journal_of(&bus);
            let calls = journal[journal_before..]
                .iter()
                .filter(|event| event.kind.starts_with("call."))
                .collect::<Vec<_>>();
            assert_eq!(
                calls.len(),
                2,
                "{label}: one started and one terminal event, never a second pair: {calls:?}"
            );
            assert_eq!(calls[0].kind, "call.started", "{label}: {calls:?}");
            assert_eq!(calls[1].kind, "call.finished", "{label}: {calls:?}");
            assert_eq!(
                calls[0].trace, calls[1].trace,
                "{label}: both halves carry one trace: {calls:?}"
            );
            assert!(calls[0].trace.is_some(), "{label}: the pair is joinable");
            if let Some(trace) = trace {
                assert_eq!(
                    calls[0].trace,
                    Some(json!({ "call": trace })),
                    "{label}: the console's trace is kept, not re-minted: {calls:?}"
                );
            }
            assert_eq!(
                calls[1].seq,
                calls[0].seq + 1,
                "{label}: the pair is adjacent, so nothing else was recorded in between"
            );
            for event in &calls {
                assert_eq!(
                    event.payload["door"], door,
                    "{label}: the row names the door it arrived through: {event:?}"
                );
            }

            let audit = audit_lines_of(&config);
            let written = &audit[audit_before..];
            assert_eq!(
                written.len(),
                2,
                "{label}: one authorization decision, written once: {written:?}"
            );
            assert_eq!(written[0]["event"], "begin", "{label}: {written:?}");
            assert_eq!(written[0]["decision"], "allow", "{label}: {written:?}");
            assert_eq!(written[1]["event"], "end", "{label}: {written:?}");
            assert_eq!(
                written[0]["id"], written[1]["id"],
                "{label}: the halves share one call id: {written:?}"
            );
            assert_eq!(
                written[0]["transport"], door,
                "{label}: the audit names the same door: {written:?}"
            );
        }
    }

    #[tokio::test]
    async fn an_assertion_frame_is_one_policy_pass_and_one_call_record() {
        let (server, config, bus, _dir) = journaled_server("mcp-principal-one-pair");
        let server = server.with_c1_verify(true);
        assert!(server.c1_verify(), "the door carries the documented flag");
        let target = format!("mcp:{}", "ab".repeat(32));
        let pin = crate::node::WorkspacePin::from_credential(&"07".repeat(16), 1);
        let door = crate::remote::PrincipalDoor {
            target: &target,
            pin: Some(pin),
            replay: server.principal_replay(),
            root_key: Some(ed25519_dalek::SigningKey::from_bytes(&[0x44; 32]).verifying_key()),
        };
        let now = crate::http::now_ms().max(0) as u64;
        let credential = crate::remote::tests::signed_principal_at(
            &target,
            summrise_protocol::Role::Operator,
            None,
            now,
        );
        let request = crate::remote::tests::served_request();
        let admitted = crate::remote::admit_principal(
            &credential,
            &door,
            &crate::principal::RequestBinding::Mcp(&request),
            now as i64,
        )
        .expect("a signed principal is admitted once");
        let caller = Caller::Principal {
            principal: &admitted,
            arrival: super::Arrival::Console,
            trace: Some("principal-1"),
        };

        let journal_before = journal_of(&bus).len();
        let audit_before = audit_lines_of(&config).len();
        let answer = server
            .dispatch(Call {
                tool: "state.get",
                arguments: serde_json::Map::new(),
                caller,
            })
            .await;
        assert!(answer.outcome.is_ok(), "the allowed call runs");
        assert!(answer.journal_seq.is_some(), "the call has one row");

        let journal = journal_of(&bus);
        let calls = journal[journal_before..]
            .iter()
            .filter(|event| event.kind.starts_with("call."))
            .collect::<Vec<_>>();
        assert_eq!(calls.len(), 2, "one journal pair, not two: {calls:?}");
        assert_eq!(calls[0].kind, "call.started");
        assert_eq!(calls[1].kind, "call.finished");
        assert_eq!(calls[0].trace, Some(json!({ "call": "principal-1" })));

        let written = &audit_lines_of(&config)[audit_before..];
        assert_eq!(written.len(), 2, "one audit pair, not two: {written:?}");
        assert_eq!(written[0]["event"], "begin");
        assert_eq!(written[0]["decision"], "allow");
        assert_eq!(written[1]["event"], "end");
        assert_eq!(written[0]["id"], written[1]["id"]);
        assert_eq!(written[0]["transport"], "console");
        assert!(
            serde_json::to_string(written).is_ok_and(|text| !text.contains("07070707")),
            "the audit names no principal id"
        );
    }

    #[tokio::test]
    async fn a_refused_call_is_one_pair_never_two() {
        let (server, config, bus, _dir) = journaled_server("mcp-refused-one-pair");
        let grant = grant_for(&["state.get"]);
        let scopes = ["state.get".to_owned()];

        for (label, caller, door, trace) in door_callers(&grant, &scopes) {
            let journal_before = journal_of(&bus).len();
            let audit_before = audit_lines_of(&config).len();

            let answer = server
                .dispatch(Call {
                    tool: "no.such.tool",
                    arguments: serde_json::Map::new(),
                    caller,
                })
                .await;

            assert!(answer.outcome.is_err(), "{label}: the call is refused");
            assert!(
                answer.journal_seq.is_some(),
                "{label}: the refusal has a row"
            );

            let journal = journal_of(&bus);
            let calls = journal[journal_before..]
                .iter()
                .filter(|event| event.kind.starts_with("call."))
                .collect::<Vec<_>>();
            assert_eq!(
                calls.len(),
                2,
                "{label}: a refusal is one pair, never a second started or a second denial: {calls:?}"
            );
            assert_eq!(calls[0].kind, "call.started", "{label}: {calls:?}");
            assert_eq!(
                calls[1].kind, "call.denied",
                "{label}: the terminal half is the denial: {calls:?}"
            );
            assert_eq!(
                calls
                    .iter()
                    .filter(|event| event.kind == "call.started")
                    .count(),
                1,
                "{label}: exactly one started half"
            );
            assert_eq!(
                calls
                    .iter()
                    .filter(|event| event.kind == "call.denied")
                    .count(),
                1,
                "{label}: exactly one denial"
            );
            assert_eq!(
                calls[0].trace, calls[1].trace,
                "{label}: both halves carry one trace: {calls:?}"
            );
            if let Some(trace) = trace {
                assert_eq!(
                    calls[0].trace,
                    Some(json!({ "call": trace })),
                    "{label}: the console's trace is kept: {calls:?}"
                );
            }
            assert_eq!(
                calls[1].seq,
                calls[0].seq + 1,
                "{label}: the pair is adjacent"
            );
            assert_eq!(
                calls[1].payload["door"], door,
                "{label}: the denial names the door: {calls:?}"
            );

            let audit = audit_lines_of(&config);
            let written = &audit[audit_before..];
            assert_eq!(
                written.len(),
                2,
                "{label}: one begin and one end row, no second decision: {written:?}"
            );
            assert_eq!(written[0]["event"], "begin", "{label}: {written:?}");
            assert_eq!(written[0]["decision"], "deny", "{label}: {written:?}");
            assert_eq!(written[1]["event"], "end", "{label}: {written:?}");
            assert_eq!(
                written[0]["id"], written[1]["id"],
                "{label}: the halves share one call id: {written:?}"
            );
        }
    }

    #[tokio::test]
    async fn state_get_names_the_record_and_its_bounds() {
        let (server, _config, _bus, _dir) = journaled_server("mcp-state-record");
        let reply = tools_call(&server, "state.get", json!({})).await;
        assert!(reply.get("error").is_none(), "{reply}");
        let document: Value =
            serde_json::from_str(text_of(&reply)).expect("state.get answers one document");
        let record = &document["record"];
        assert!(
            record["path"]
                .as_str()
                .is_some_and(|path| path.ends_with("record.db")),
            "the page can name the file: {document}"
        );
        assert_eq!(record["schema_version"], 1);
        assert!(
            record["last_seq"].as_u64().is_some_and(|seq| seq >= 1),
            "the audited call is a row: {document}"
        );
        assert!(
            record["oldest_seq"].as_u64().is_some_and(|seq| seq >= 1),
            "the retained window starts at the first row: {document}"
        );
    }

    #[tokio::test]
    async fn state_get_returns_the_event_tail_oldest_first() {
        let device = start("mcp-state-events").await;
        fs::write(
            device.config.data.join("events.jsonl"),
            "{\"ts_ms\":1,\"kind\":\"repaired\",\"from\":\"baseline\"}\n\
             {\"ts_ms\":2,\"kind\":\"state_quarantined\"}\n\
             a line the device wrote but did not encode as JSON\n",
        )
        .expect("the event fixture is written");
        let mut client = Client::authorized(&device);
        client.initialize().await;

        let reply = client.call("state.get", json!({})).await;

        assert!(reply.get("error").is_none(), "{reply}");
        assert_eq!(reply["result"]["isError"], false, "{reply}");
        let document: Value =
            serde_json::from_str(text_of(&reply)).expect("state.get returns one JSON document");
        let events = document["events"]
            .as_array()
            .unwrap_or_else(|| panic!("state.get answers an event tail: {document}"));
        assert_eq!(
            events[..3],
            [
                json!({ "ts_ms": 1, "kind": "repaired", "from": "baseline" }),
                json!({ "ts_ms": 2, "kind": "state_quarantined" }),
                json!("a line the device wrote but did not encode as JSON"),
            ],
            "the tail is the device's lines, oldest first, and a line that is not JSON survives as text: {document}"
        );
        assert_eq!(
            events.len(),
            4,
            "the device wrote three lines and audited this call: {document}"
        );
        assert_eq!(
            events[3]["tool"], "state.get",
            "the call reading the tail is its newest event: {document}"
        );
    }

    #[tokio::test]
    async fn state_get_still_answers_when_the_event_log_is_absent() {
        let device = start("mcp-state-no-events").await;
        assert!(
            !device.config.data.join("events.jsonl").exists(),
            "the fixture starts without an event log"
        );
        let mut client = Client::authorized(&device);
        client.initialize().await;

        let reply = client.call("state.get", json!({})).await;

        assert!(reply.get("error").is_none(), "{reply}");
        assert_eq!(reply["result"]["isError"], false, "{reply}");
        let document: Value =
            serde_json::from_str(text_of(&reply)).expect("state.get returns one JSON document");
        let events = document["events"]
            .as_array()
            .unwrap_or_else(|| panic!("state.get answers an event tail: {document}"));
        assert_eq!(
            events.len(),
            1,
            "a missing log contributes nothing; this call's own audit line is the only event: {document}"
        );
        assert_eq!(events[0]["event"], "begin", "{document}");
        assert_eq!(events[0]["tool"], "state.get", "{document}");
        assert_eq!(document["health"]["status"], "ok", "{document}");
    }

    #[tokio::test]
    async fn state_get_survives_an_unreadable_event_log() {
        let device = start("mcp-state-events-unreadable").await;
        // A log that is not UTF-8 is unwritable as text but still appendable, so the call reaches
        // the handler and the best-effort read is the thing under test.
        fs::write(device.config.data.join("events.jsonl"), [0xff, 0xfe])
            .expect("the unreadable fixture is written");
        let mut client = Client::authorized(&device);
        client.initialize().await;

        let reply = client.call("state.get", json!({})).await;

        assert!(reply.get("error").is_none(), "{reply}");
        assert_eq!(reply["result"]["isError"], false, "{reply}");
        let document: Value =
            serde_json::from_str(text_of(&reply)).expect("state.get returns one JSON document");
        assert_eq!(
            document["events"],
            Value::Null,
            "an unreadable event log is 'the device cannot say', not a claim that nothing was recorded: {document}"
        );
        assert_eq!(
            document["health"]["status"], "ok",
            "the document half still answers: {document}"
        );
    }

    #[tokio::test]
    async fn state_get_reports_a_poisoned_document_without_failing_the_call() {
        let device = start("mcp-state-poisoned").await;
        fs::write(
            device.config.data.join("state.json"),
            "{ this is not a state document",
        )
        .expect("the corrupt fixture is written");
        fs::write(
            device.config.data.join("events.jsonl"),
            "{\"ts_ms\":7,\"kind\":\"state_quarantined\"}\n",
        )
        .expect("the event fixture is written");
        let mut client = Client::authorized(&device);
        client.initialize().await;

        let reply = client.call("state.get", json!({})).await;

        assert!(reply.get("error").is_none(), "{reply}");
        assert_eq!(reply["result"]["isError"], false, "{reply}");
        let document: Value =
            serde_json::from_str(text_of(&reply)).expect("the failure is a document, not an error");
        assert_eq!(
            document["state"],
            Value::Null,
            "an unreadable document is reported as absent, not invented: {document}"
        );
        assert_eq!(
            document["health"]["status"], "degraded",
            "health is the same readiness answer /api/health gives: {document}"
        );
        assert_eq!(document["health"]["poisoned"], true);
        assert!(
            document["health"]["reason"]
                .as_str()
                .is_some_and(|reason| reason.starts_with("state:")),
            "the reason names the poisoned subsystem: {document}"
        );
        assert_eq!(
            document["events"][0],
            json!({ "ts_ms": 7, "kind": "state_quarantined" }),
            "a poisoned document does not hide the events the device still has: {document}"
        );
        assert_eq!(
            document["events"][1]["tool"], "state.get",
            "the events half still answers even though the document half is poisoned: {document}"
        );
    }

    /// The traces a freshly journaled fixture holds for the calls it served, newest last.
    fn call_traces(bus: &summrise_bus::Bus) -> Vec<String> {
        journal_of(bus)
            .into_iter()
            .filter(|event| event.kind == "call.started")
            .filter_map(|event| event.trace)
            .filter_map(|trace| trace.get("call").and_then(Value::as_str).map(str::to_owned))
            .collect()
    }

    /// A `journal.read` answer parsed out of a `tools/call` reply.
    fn read_window_of(reply: &Value) -> Value {
        assert_eq!(reply["result"]["isError"], false, "{reply}");
        serde_json::from_str(text_of(reply)).expect("journal.read answers one JSON document")
    }

    #[tokio::test]
    async fn an_old_console_journal_txn_argument_is_stripped_before_the_parser() {
        let (server, config, _bus, _dir) = journaled_server("mcp-journal-old-console-txn");
        assert!(
            server
                .txns()
                .working_device_scope(&summrise_core::Holder::install())
                .is_none(),
            "the old console's stray id is not a working transaction"
        );

        let reply = server
            .handle(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 5,
                    "method": "tools/call",
                    "params": {
                        "name": "journal.read",
                        "arguments": { "limit": 5, "txn": "old-console-txn" }
                    }
                }),
                super::Caller::Owner,
            )
            .await;

        assert!(reply.get("error").is_none(), "{reply}");
        assert_eq!(reply["result"]["isError"], false, "{reply}");
        let document: Value =
            serde_json::from_str(text_of(&reply)).expect("journal.read answers one JSON document");
        assert_eq!(document["journal"], true, "{document}");

        let lines = audit_lines_of(&config);
        let begin = audit_half(&lines, "journal.read", "begin");
        assert_eq!(begin["decision"], "allow", "{begin}");
        assert!(
            begin["txn"].is_null(),
            "the stray txn is not audited: {begin}"
        );
        let end = lines
            .iter()
            .find(|line| line["event"] == "end" && line["id"] == begin["id"])
            .expect("the journal read has an end line");
        assert!(end["txn"].is_null(), "the exempt read has no txn: {end}");
    }

    #[tokio::test]
    async fn journal_read_answers_the_newest_rows_with_their_own_frame() {
        let (server, _config, _bus, _dir) = journaled_server("mcp-journal-read-window");
        let reply = tools_call(&server, "files.list", json!({ "path": "." })).await;
        assert_eq!(reply["result"]["isError"], false, "{reply}");

        let reply = tools_call(&server, "journal.read", json!({ "limit": 2 })).await;
        let document = read_window_of(&reply);
        assert_eq!(document["journal"], true, "{document}");
        let rows = document["rows"].as_array().expect("rows are an array");
        assert_eq!(
            rows.len(),
            2,
            "the window is the limit it was asked for: {document}"
        );
        // Newest first, and each row carries the envelope's own frame.
        assert!(
            rows[0]["seq"].as_u64() >= rows[1]["seq"].as_u64(),
            "rows are newest first: {document}"
        );
        for row in rows {
            assert!(row["seq"].as_u64().unwrap_or(0) > 0, "{row}");
            assert!(
                row["ts"].as_str().is_some_and(|ts| !ts.is_empty()),
                "a row carries the machine's own clock: {row}"
            );
            assert!(
                row["type"].as_str().is_some_and(|kind| !kind.is_empty()),
                "a row names its kind: {row}"
            );
            assert!(
                row["payload_bytes"].as_u64().is_some(),
                "every row says how much its payload held: {row}"
            );
        }
        // The journal holds more than these two, and the answer says so.
        assert_eq!(
            document["more"], true,
            "the window was cut, and the answer must say so: {document}"
        );
    }

    #[tokio::test]
    async fn journal_read_carries_a_door_whose_started_half_is_one_row_past_the_page() {
        let (server, _config, _bus, _dir) = journaled_server("mcp-journal-read-door-boundary");
        let reply = tools_call(&server, "host.facts", json!({})).await;
        assert_eq!(reply["result"]["isError"], false, "{reply}");

        // The newest rows are this read's own `call.started` and then the outcome under test; the
        // outcome's arrival is the row below the page of two. Reading one row past the page is what
        // keeps the door on the outcome.
        let document =
            read_window_of(&tools_call(&server, "journal.read", json!({ "limit": 2 })).await);
        let rows = document["rows"].as_array().expect("rows are an array");
        assert_eq!(rows.len(), 2, "the page is its limit: {document}");
        let outcome = rows
            .iter()
            .find(|row| row["type"] == "call.finished" && row["tool"] == "host.facts")
            .unwrap_or_else(|| panic!("the page holds the call's outcome: {document}"));
        assert_eq!(
            outcome["door"], "loopback",
            "the door crossed the page boundary from the started half: {document}"
        );
        assert_eq!(
            document["more"], true,
            "the row below the page still exists: {document}"
        );
    }

    #[tokio::test]
    async fn a_journal_read_refusal_names_the_rule_and_never_the_value() {
        let (server, _config, _bus, _dir) = journaled_server("mcp-journal-read-refusal");
        // The bound is the rule; the number that crossed it is the caller's.
        let reply = tools_call(&server, "journal.read", json!({ "limit": 201 })).await;
        let message = reply["error"]["message"].as_str().unwrap_or_default();
        assert!(
            message.contains("between 1 and 200"),
            "the refusal states the bound: {message}"
        );
        assert!(
            !message.contains("201"),
            "the refusal never echoes the value: {message}"
        );
        // An unknown argument is the caller's bytes too; the rule is the two keys this tool takes.
        let reply = tools_call(
            &server,
            "journal.read",
            json!({ "limit": 5, "secret_argument": "SENTINELVALUE" }),
        )
        .await;
        let message = reply["error"]["message"].as_str().unwrap_or_default();
        assert!(
            message.contains("`limit`") && message.contains("`before_seq`"),
            "the refusal names the rule: {message}"
        );
        assert!(
            !message.contains("secret_argument") && !message.contains("SENTINELVALUE"),
            "no argument name or value reaches the sentence: {message}"
        );
    }

    #[tokio::test]
    async fn journal_read_pages_older_rows_behind_a_sequence() {
        let (server, _config, bus, _dir) = journaled_server("mcp-journal-read-page");
        for _ in 0..3 {
            let reply = tools_call(&server, "host.facts", json!({})).await;
            assert_eq!(reply["result"]["isError"], false, "{reply}");
        }
        let document =
            read_window_of(&tools_call(&server, "journal.read", json!({ "limit": 2 })).await);
        let rows = document["rows"].as_array().expect("rows are an array");
        let oldest_shown = rows
            .last()
            .and_then(|row| row["seq"].as_u64())
            .expect("the page names a sequence");

        let next = read_window_of(
            &tools_call(
                &server,
                "journal.read",
                json!({ "limit": 2, "before_seq": oldest_shown }),
            )
            .await,
        );
        let next_rows = next["rows"].as_array().expect("rows are an array");
        assert!(
            next_rows
                .iter()
                .all(|row| row["seq"].as_u64().unwrap_or(0) < oldest_shown),
            "`before_seq` is exclusive, so a page never repeats a row: {next}"
        );
        assert!(
            next_rows
                .iter()
                .any(|row| row["seq"].as_u64().unwrap_or(0) < oldest_shown),
            "the journal holds older rows than the first page: {next}"
        );
        assert!(
            bus.last_seq() >= oldest_shown,
            "the fixture's journal is the one being read"
        );
    }

    #[tokio::test]
    async fn journal_read_summarises_a_call_without_its_payload() {
        let (server, _config, _bus, _dir) = journaled_server("mcp-journal-read-call");
        let call = tools_call(&server, "host.facts", json!({})).await;
        assert_eq!(call["result"]["isError"], false, "{call}");

        // The call's outcome is somewhere in the newest rows; read enough to be sure it is included.
        let document =
            read_window_of(&tools_call(&server, "journal.read", json!({ "limit": 20 })).await);
        let rows = document["rows"].as_array().expect("rows are an array");
        let finished = rows
            .iter()
            .find(|row| row["type"] == "call.finished")
            .unwrap_or_else(|| panic!("the call's outcome is retained: {document}"));
        assert_eq!(
            finished["tool"], "host.facts",
            "a call row names its tool: {finished}"
        );
        assert_eq!(
            finished["ok"], true,
            "a call row carries its outcome: {finished}"
        );
        assert_eq!(
            finished["door"], "loopback",
            "a call row carries the door it arrived by: {finished}"
        );
        assert!(
            finished["trace"]
                .as_str()
                .is_some_and(|trace| !trace.is_empty()),
            "a call row carries the trace it is joined by: {finished}"
        );
        // **THE SUMMARY IS THE POINT.** The payload's facts are not relayed: a read that carried
        // them would let one call answer with a machine's file contents.
        assert!(
            finished.get("payload").is_none(),
            "no row relays a payload: {finished}"
        );
        assert!(
            finished["payload_bytes"].as_u64().unwrap_or(0) > 0,
            "the payload's size stands in for its contents: {finished}"
        );
    }

    #[tokio::test]
    async fn journal_read_without_a_journal_answers_that_there_is_none() {
        let (server, _config, _dir) = console_server("mcp-journal-read-absent");

        let reply = tools_call(&server, "journal.read", json!({ "limit": 5 })).await;
        assert_eq!(
            reply["result"]["isError"], false,
            "no journal is a fact, not a failure: {reply}"
        );
        let document: Value =
            serde_json::from_str(text_of(&reply)).expect("journal.read answers one JSON document");
        assert_eq!(
            document,
            json!({
                "journal": false,
                "oldest_seq": 0,
                "last_seq": 0,
                "rows": [],
                "more": false,
            }),
            "a device with no journal says so instead of answering an empty window: {document}"
        );
    }

    #[tokio::test]
    async fn journal_read_refuses_a_window_it_cannot_serve() {
        let (server, _config, _bus, _dir) = journaled_server("mcp-journal-read-malformed");
        for arguments in [
            json!({}),
            json!({ "limit": 0 }),
            json!({ "limit": 201 }),
            json!({ "limit": -1 }),
            json!({ "limit": "5" }),
            json!({ "limit": 5, "before_seq": 0 }),
            json!({ "limit": 5, "before_seq": "7" }),
            json!({ "limit": 5, "traces": ["call-1"] }),
        ] {
            let reply = tools_call(&server, "journal.read", arguments.clone()).await;
            let error = reply
                .get("error")
                .unwrap_or_else(|| panic!("a malformed window is refused: {arguments} -> {reply}"));
            assert_eq!(
                error["code"], -32602,
                "the refusal is a protocol error: {arguments} -> {reply}"
            );
            let message = error["message"].as_str().unwrap_or_default();
            assert!(
                message.contains("journal.read"),
                "the refusal names the tool: {message}"
            );
        }
    }

    #[tokio::test]
    async fn journal_get_finds_a_call_the_journal_retains() {
        let (server, _config, bus, _dir) = journaled_server("mcp-journal-get-found");
        let reply = tools_call(&server, "host.facts", json!({})).await;
        assert_eq!(reply["result"]["isError"], false, "{reply}");
        let trace = call_traces(&bus)
            .pop()
            .expect("the call wrote a pair with a trace");

        let reply = tools_call(&server, "journal.get", json!({ "traces": [trace.clone()] })).await;
        assert_eq!(reply["result"]["isError"], false, "{reply}");
        let document: Value =
            serde_json::from_str(text_of(&reply)).expect("journal.get answers one JSON document");
        assert_eq!(document["journal"], true, "{document}");
        assert_eq!(
            document["traces"],
            json!([trace]),
            "the asked trace is retained, in the order asked: {document}"
        );
        assert_eq!(
            document["missing"],
            json!([]),
            "a retained trace is not missing: {document}"
        );
        assert!(
            document["last_seq"].as_u64().unwrap_or(0) > 0,
            "the journal's bounds are its own: {document}"
        );
        assert_eq!(
            document["bounded"], false,
            "a journal this small is scanned whole: {document}"
        );
        assert!(
            document["scanned"].as_u64().unwrap_or(0) > 0,
            "the scan says how many rows it read: {document}"
        );
    }

    #[tokio::test]
    async fn journal_get_names_an_unknown_trace_as_missing() {
        let (server, _config, _bus, _dir) = journaled_server("mcp-journal-get-missing");

        let reply = tools_call(
            &server,
            "journal.get",
            json!({ "traces": ["call-not-here"] }),
        )
        .await;
        assert_eq!(reply["result"]["isError"], false, "{reply}");
        let document: Value =
            serde_json::from_str(text_of(&reply)).expect("journal.get answers one JSON document");
        assert_eq!(document["journal"], true, "{document}");
        assert_eq!(
            document["traces"],
            json!([]),
            "nothing in the journal carries the asked trace: {document}"
        );
        assert_eq!(
            document["missing"],
            json!(["call-not-here"]),
            "a trace the retained journal does not hold is missing: {document}"
        );
    }

    #[tokio::test]
    async fn journal_get_without_a_journal_answers_that_there_is_none() {
        let (server, _config, _dir) = console_server("mcp-journal-get-absent");

        let reply = tools_call(&server, "journal.get", json!({ "traces": ["call-1"] })).await;
        assert_eq!(
            reply["result"]["isError"], false,
            "no journal is a fact, not a failure: {reply}"
        );
        let document: Value =
            serde_json::from_str(text_of(&reply)).expect("journal.get answers one JSON document");
        assert_eq!(
            document,
            json!({
                "journal": false,
                "oldest_seq": 0,
                "last_seq": 0,
                "scanned": 0,
                "bounded": false,
                "traces": [],
                "missing": [],
            }),
            "a device with no journal says so instead of guessing: {document}"
        );
    }

    #[tokio::test]
    async fn journal_get_refuses_a_malformed_trace_list() {
        let (server, _config, _bus, _dir) = journaled_server("mcp-journal-get-malformed");
        let too_long = "a".repeat(129);
        let too_many = vec!["a"; 513];
        for arguments in [
            json!({}),
            json!({ "traces": "call-1" }),
            json!({ "traces": [] }),
            json!({ "traces": [7] }),
            json!({ "traces": [""] }),
            json!({ "traces": [too_long] }),
            json!({ "traces": too_many }),
        ] {
            let reply = tools_call(&server, "journal.get", arguments.clone()).await;
            assert!(
                reply.get("result").is_none(),
                "a malformed list is a protocol error, not an answer: {arguments} {reply}"
            );
            assert_eq!(
                reply["error"]["code"],
                json!(-32602),
                "invalid params is JSON-RPC's protocol code: {arguments} {reply}"
            );
            let message = reply["error"]["message"].as_str().unwrap_or_default();
            assert!(
                message.starts_with("journal.get: ") && message.len() > "journal.get: ".len(),
                "the refusal names the tool and the rule: {arguments} {message:?}"
            );
        }
    }

    #[tokio::test]
    async fn the_shared_root_is_opt_in_and_its_paths_stay_inside_it() {
        let device = start_with_shared("mcp-files-shared").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;

        let written = client
            .call(
                "files.write",
                json!({ "root": "shared", "path": "tmp.txt", "content": "shared bytes" }),
            )
            .await;
        assert!(written.get("error").is_none(), "{written}");
        assert_eq!(written["result"]["isError"], false, "{written}");
        assert_eq!(
            fs::read_to_string(
                device
                    .config
                    .files_shared_root
                    .as_ref()
                    .expect("the fixture configured a shared root")
                    .join("tmp.txt")
            )
            .expect("the shared file exists"),
            "shared bytes"
        );

        // The workspace is still separate, and a root the operator did not configure is refused.
        let workspace = client.call("files.list", json!({ "path": "" })).await;
        assert!(!text_of(&workspace).contains("tmp.txt"));
        let refused = client
            .call(
                "files.write",
                json!({ "root": "elsewhere", "path": "x.txt", "content": "x" }),
            )
            .await;
        assert!(
            refused.get("error").is_some() || refused["result"]["isError"] == json!(true),
            "{refused}"
        );
    }

    #[tokio::test]
    async fn a_file_written_through_mcp_reads_back_through_mcp() {
        let device = start("mcp-files-round-trip").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;

        // The root exists (the process creates it at startup); `notes` does not until mkdir.
        assert!(
            !device.config.files_root.join("notes").exists(),
            "the fixture starts without the directory the client is about to create"
        );
        let made = client.call("files.mkdir", json!({ "path": "notes" })).await;
        assert!(made.get("error").is_none(), "{made}");
        assert_eq!(made["result"]["isError"], false, "{made}");

        let written = client
            .call(
                "files.write",
                json!({ "path": "notes/todo.txt", "content": "buy milk" }),
            )
            .await;
        assert!(written.get("error").is_none(), "{written}");
        assert_eq!(written["result"]["isError"], false, "{written}");

        // Binary in, binary out: the same path, the bytes carried as base64.
        let binary = vec![0u8, 159, 146, 150, 0, 255, 10, 13];
        let encoded = BASE64.encode(&binary);
        let written = client
            .call(
                "files.write",
                json!({ "path": "notes/blob.bin", "content": encoded, "encoding": "base64" }),
            )
            .await;
        assert!(written.get("error").is_none(), "{written}");
        let decoded = client
            .call(
                "files.read",
                json!({ "path": "notes/blob.bin", "encoding": "base64" }),
            )
            .await;
        let returned = BASE64
            .decode(text_of(&decoded))
            .expect("the answer is base64");
        assert_eq!(returned, binary, "the bytes survive the round trip");

        // A text read of binary is refused with the remedy in the message, not silently mangled.
        let refused = client
            .call("files.read", json!({ "path": "notes/blob.bin" }))
            .await;
        assert_eq!(refused["result"]["isError"], true, "{refused}");
        assert!(
            text_of(&refused).contains("base64"),
            "the refusal names the encoding to ask for: {}",
            text_of(&refused)
        );

        let read = client
            .call("files.read", json!({ "path": "notes/todo.txt" }))
            .await;
        assert_eq!(text_of(&read), "buy milk");

        let listed = client.call("files.list", json!({ "path": "notes" })).await;
        let entries: Value = serde_json::from_str(text_of(&listed)).expect("list is JSON");
        let todo = entries
            .as_array()
            .expect("list is an array")
            .iter()
            .find(|entry| entry["name"] == "todo.txt")
            .expect("the text file is listed");
        assert_eq!(todo["kind"], "file");
        assert_eq!(todo["len"], 8);
    }

    #[tokio::test]
    async fn memory_appended_through_mcp_is_found_by_search() {
        let device = start("mcp-memory-round-trip").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;

        let appended = client
            .call(
                "memory.append",
                json!({ "text": "the device remembers this", "tags": ["arch"] }),
            )
            .await;
        assert!(appended.get("error").is_none(), "{appended}");
        let appended: Value = serde_json::from_str(text_of(&appended)).expect("append is JSON");
        assert_eq!(appended["appended"], true);
        let id = appended["id"]
            .as_str()
            .expect("append answers the id it minted")
            .to_owned();
        assert_eq!(id.len(), 16, "an id is 8 random bytes as hex: {id}");

        let found = client
            .call("memory.search", json!({ "query": "remembers" }))
            .await;
        let entries: Value = serde_json::from_str(text_of(&found)).expect("search is JSON");
        assert_eq!(entries[0]["id"], id, "search names the entry it returns");
        assert_eq!(entries[0]["text"], "the device remembers this");
        assert_eq!(entries[0]["tags"], json!(["arch"]));

        let hits: Vec<String> = fs::read_to_string(device.config.data.join("memory.jsonl"))
            .expect("the append is on disk")
            .lines()
            .map(str::to_owned)
            .collect();
        assert_eq!(hits.len(), 1, "append-only: one entry, one line");
    }

    #[tokio::test]
    async fn memory_entries_are_corrected_and_retired_by_id_through_mcp() {
        let device = start("mcp-memory-edit").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;

        let appended = client
            .call(
                "memory.append",
                json!({ "text": "first version", "tags": ["draft"] }),
            )
            .await;
        let appended: Value = serde_json::from_str(text_of(&appended)).expect("append is JSON");
        let id = appended["id"]
            .as_str()
            .expect("append answers the id it minted")
            .to_owned();

        let updated = client
            .call(
                "memory.update",
                json!({ "id": id, "text": "second version", "tags": ["final"] }),
            )
            .await;
        assert!(updated.get("error").is_none(), "{updated}");
        assert_eq!(updated["result"]["isError"], false, "{updated}");
        let updated: Value = serde_json::from_str(text_of(&updated)).expect("update is JSON");
        assert_eq!(
            updated,
            json!({ "id": id, "text": "second version", "tags": ["final"] }),
            "an update answers exactly the entry it wrote, and cannot change its name"
        );

        let old = client
            .call("memory.search", json!({ "query": "first version" }))
            .await;
        let old: Value = serde_json::from_str(text_of(&old)).expect("search is JSON");
        assert!(
            old.as_array().expect("search is an array").is_empty(),
            "the superseded text is not returned: {old}"
        );
        let found = client
            .call("memory.search", json!({ "query": "second version" }))
            .await;
        let found: Value = serde_json::from_str(text_of(&found)).expect("search is JSON");
        assert_eq!(found[0]["id"], id);
        assert_eq!(found[0]["tags"], json!(["final"]));

        let listed = client.call("memory.list", json!({})).await;
        let listed: Value = serde_json::from_str(text_of(&listed)).expect("list is JSON");
        assert_eq!(listed[0]["id"], id, "list names the entry it returns");
        assert_eq!(listed[0]["text"], "second version");

        let deleted = client.call("memory.delete", json!({ "id": id })).await;
        assert!(deleted.get("error").is_none(), "{deleted}");
        assert_eq!(deleted["result"]["isError"], false, "{deleted}");
        let deleted: Value = serde_json::from_str(text_of(&deleted)).expect("delete is JSON");
        assert_eq!(deleted, json!({ "deleted": true, "id": id }));

        let listed = client.call("memory.list", json!({})).await;
        let listed: Value = serde_json::from_str(text_of(&listed)).expect("list is JSON");
        assert!(
            listed.as_array().expect("list is an array").is_empty(),
            "a retired entry is gone from every read: {listed}"
        );

        let again = client.call("memory.delete", json!({ "id": id })).await;
        assert_eq!(again["result"]["isError"], true, "{again}");
        assert!(
            text_of(&again).contains(&id),
            "the refusal names the id that is no longer live: {}",
            text_of(&again)
        );
    }

    #[tokio::test]
    async fn an_update_of_an_unknown_id_is_a_tool_error_that_names_it() {
        let device = start("mcp-memory-no-such-entry").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;

        let refused = client
            .call(
                "memory.update",
                json!({ "id": "no-such-id", "text": "nothing", "tags": [] }),
            )
            .await;

        assert!(refused.get("error").is_none(), "the tool ran: {refused}");
        assert_eq!(refused["result"]["isError"], true, "{refused}");
        assert!(
            text_of(&refused).contains("no-such-id"),
            "a refusal names the id the caller named: {}",
            text_of(&refused)
        );

        let refused = client
            .call("memory.delete", json!({ "id": "also-missing" }))
            .await;
        assert_eq!(refused["result"]["isError"], true, "{refused}");
        assert!(
            text_of(&refused).contains("also-missing"),
            "a delete refusal names its id too: {}",
            text_of(&refused)
        );
    }

    #[tokio::test]
    async fn monitor_tools_round_trip_through_mcp() {
        let device = start("mcp-monitor").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback listener");
        let port = listener.local_addr().expect("the bound address").port();

        let added = client
            .call(
                "monitor.add",
                json!({
                    "kind": "tcp",
                    "host": "127.0.0.1",
                    "port": port,
                    "interval_ms": monitor::MIN_INTERVAL_MS,
                }),
            )
            .await;
        assert!(added.get("error").is_none(), "{added}");
        let target: Value = serde_json::from_str(text_of(&added)).expect("the target is JSON");
        let id = target["id"]
            .as_str()
            .expect("the target has an id")
            .to_owned();
        assert_eq!(target["kind"], "tcp");

        let probed = client.call("monitor.probe", json!({ "id": id })).await;
        let sample: Value = serde_json::from_str(text_of(&probed)).expect("the sample is JSON");
        assert_eq!(sample["ok"], true, "a listening socket answers: {sample}");
        assert!(
            sample["latency_ms"].as_u64().is_some(),
            "a connection that happened has a latency: {sample}"
        );
        assert!(sample["ts"].as_u64().is_some());

        let listed = client.call("monitor.list", json!({})).await;
        let targets: Value = serde_json::from_str(text_of(&listed)).expect("the list is JSON");
        let rows = targets.as_array().expect("the list is an array");
        assert_eq!(rows.len(), 1, "one watch is one row");
        assert_eq!(rows[0]["id"], id);
        assert_eq!(rows[0]["kind"], "tcp");
        assert_eq!(rows[0]["port"], port);
        assert_eq!(rows[0]["interval_ms"], monitor::MIN_INTERVAL_MS);
        assert_eq!(
            rows[0]["summary"]["up_now"], true,
            "the manual probe is in the target's series: {targets}"
        );

        let status = client.call("monitor.status", json!({ "id": id })).await;
        let summary: Value = serde_json::from_str(text_of(&status)).expect("the summary is JSON");
        assert_eq!(summary, rows[0]["summary"], "status is the list's summary");

        let removed = client.call("monitor.remove", json!({ "id": id })).await;
        let removed: Value = serde_json::from_str(text_of(&removed)).expect("the result is JSON");
        assert_eq!(removed["removed"], true);
        let listed = client.call("monitor.list", json!({})).await;
        let targets: Value = serde_json::from_str(text_of(&listed)).expect("the list is JSON");
        assert!(targets.as_array().expect("an array").is_empty());

        let again = client.call("monitor.remove", json!({ "id": id })).await;
        let again: Value = serde_json::from_str(text_of(&again)).expect("the result is JSON");
        assert_eq!(
            again["removed"], false,
            "removing a watch that is not there is an honest no-op"
        );
        drop(listener);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn runs_exec_list_and_get_round_trip_through_mcp() {
        let device = start("mcp-runs").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;

        let executed = client
            .call("runs.exec", json!({ "command": "echo", "args": ["hello"] }))
            .await;
        assert!(executed.get("error").is_none(), "{executed}");
        assert_eq!(executed["result"]["isError"], false, "{executed}");
        let result: Value = serde_json::from_str(text_of(&executed)).expect("exec is JSON");
        assert_eq!(result["exit_code"], 0);
        assert_eq!(result["stdout"], "hello\n");
        assert_eq!(result["timed_out"], false);
        assert_eq!(result["truncated"], false);
        assert_eq!(
            result["history_recorded"], true,
            "a writable device records every completed run"
        );
        let id = result["id"].as_str().expect("the run has an id").to_owned();

        let listed = client.call("runs.list", json!({ "limit": 5 })).await;
        let rows: Value = serde_json::from_str(text_of(&listed)).expect("list is JSON");
        let rows = rows.as_array().expect("the history is an array");
        assert_eq!(rows.len(), 1, "one run is one row");
        assert_eq!(rows[0]["id"], id);
        assert_eq!(rows[0]["command"], "echo");
        assert_eq!(rows[0]["args"], json!(["hello"]));
        assert_eq!(rows[0]["stdout_bytes"], 6);
        assert!(
            rows[0].get("stdout").is_none(),
            "a history row never carries the output body: {}",
            rows[0]
        );

        let got = client.call("runs.get", json!({ "id": id })).await;
        let row: Value = serde_json::from_str(text_of(&got)).expect("get is JSON");
        assert_eq!(row, rows[0], "get returns the row list returned");

        let unknown = client
            .call("runs.get", json!({ "id": "run-unknown" }))
            .await;
        assert_eq!(unknown["result"]["isError"], true, "{unknown}");
        assert!(
            text_of(&unknown).contains("no run has that id"),
            "an unknown id is a tool-level refusal: {unknown}"
        );

        let outside = client
            .call(
                "runs.exec",
                json!({ "command": "touch", "args": ["ran"], "cwd": "../" }),
            )
            .await;
        assert_eq!(outside["result"]["isError"], true, "{outside}");
        assert!(
            text_of(&outside).contains("the working directory"),
            "the refusal names the working directory: {outside}"
        );
    }

    // This catches both lost prefixes and false completeness below the production caps.
    #[cfg(unix)]
    #[tokio::test]
    async fn pipe_capture_nonzero_keeps_unfinished_capture_and_private_metadata() {
        let (server, config, bus, _dir) = journaled_server("mcp-open-pipe");
        let server = Arc::new(server);
        let scopes: Vec<String> = [
            "terminal.create",
            "terminal.close",
            "runs.exec",
            "runs.get",
            "runs.list",
            "txn.begin",
            "txn.commit",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        let caller = super::Caller::Console {
            token_id: "pipe-diagnostics",
            scopes: &scopes,
            allow_destructive: true,
            arrival: super::Arrival::Console,
            trace: None,
        };
        let created = call_as(
            &server,
            caller,
            "terminal.create",
            json!({"kind":"pty", "shell":"/bin/sh"}),
        )
        .await;
        assert_eq!(created["result"]["isError"], false, "{created}");
        let session = json_of(&created)["id"].as_str().unwrap().to_owned();
        let txn = txn_id_of(
            &call_as(
                &server,
                caller,
                "txn.begin",
                json!({"session": session, "purpose": "inspect inherited pipe capture"}),
            )
            .await,
        );
        let worker_server = Arc::clone(&server);
        let worker_txn = txn.clone();
        let worker_scopes = scopes.clone();
        let mut pipe = runs::open_pipe_fixture::OpenPipe::start(
            "mcp-pipe-control",
            "srm_pipe_stdout_marker",
            "sk-pipe_stderr_marker",
            3,
            move |request| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap()
                    .block_on(call_as(
                        &worker_server,
                        super::Caller::Console {
                            token_id: "pipe-diagnostics",
                            scopes: &worker_scopes,
                            allow_destructive: true,
                            arrival: super::Arrival::Console,
                            trace: None,
                        },
                        "runs.exec",
                        json!({
                            "command": request.command, "args": request.args,
                            "env": request.env, "timeout_ms": request.timeout_ms, "txn": worker_txn,
                        }),
                    ))
            },
        );
        let ready = pipe.wait_ready();
        let received = pipe.receive();
        let elapsed = pipe.elapsed();
        let live = pipe
            .holder_pid()
            .is_some_and(|pid| !crate::test_support::process_is_dead(pid));
        let request = pipe.request.clone();
        // Snapshot both owned result serialization and persisted history before distinctive late output.
        let before = received
            .as_ref()
            .ok()
            .map(|value| serde_json::to_string(value).unwrap());
        let history_before = fs::read(config.data.join(runs::HISTORY_FILE));
        let cleanup = pipe.cleanup();
        eprintln!("external MCP result: elapsed={elapsed:?} holder_live_before_release={live} cleanup={cleanup:?}");
        assert!(cleanup.is_ok(), "{cleanup:?}");
        ready.expect("SETUP: holder reached its private control read");
        let failed = received.expect("result within the fixture watchdog");
        assert!(
            live,
            "the inherited holder must remain live until result receipt"
        );
        assert!(elapsed < Duration::from_secs(15));
        assert!(failed.get("error").is_none(), "{failed}");
        assert_eq!(failed["result"]["isError"], true, "{failed}");
        assert_eq!(
            failed["result"]["content"].as_array().map(Vec::len),
            Some(1)
        );
        let capture = &failed["result"]["structuredContent"];
        assert_eq!(
            capture.as_object().map(|object| object.len()),
            Some(8),
            "{failed}"
        );
        assert_eq!(
            (
                &capture["stdout"],
                &capture["stderr"],
                &capture["truncated"]
            ),
            (
                &json!("srm_pipe_stdout_marker"),
                &json!("sk-pipe_stderr_marker"),
                &json!(true)
            ),
            "public below-cap prefix/flag tuple: {capture}"
        );
        assert_eq!(capture["exit_code"], 3);
        assert_eq!(capture["timed_out"], false);
        assert_eq!(capture["history_recorded"], true);
        let id = capture["id"].as_str().expect("a run id");
        assert!(id.starts_with("run-") && id.len() > 4);
        let duration = capture["duration_ms"].as_u64().expect("a duration");
        assert!(duration < 15_000);
        assert_eq!(
            text_of(&failed),
            format!("runs.exec: run {id} exited 3 in {duration} ms")
        );
        let got = call_as(&server, caller, "runs.get", json!({"id": id})).await;
        let row = json_of(&got);
        let listed = call_as(&server, caller, "runs.list", json!({"limit": 5})).await;
        assert_eq!(json_of(&listed), json!([row]));
        assert_eq!(row["id"], id);
        assert_eq!(row["exit_code"], 3);
        assert_eq!(row["duration_ms"], duration);
        assert_eq!(row["stdout_bytes"], 22);
        assert_eq!(row["stderr_bytes"], 21);
        assert_eq!(row["stdout_preview"], "srm_***");
        assert_eq!(row["stderr_preview"], "sk-***");
        assert_eq!(row["command"], request.command);
        assert_eq!(row["args"], json!(request.args));
        assert_eq!(
            row["cwd"],
            fs::canonicalize(&config.files_root)
                .unwrap()
                .to_string_lossy()
                .as_ref()
        );
        for field in ["env", "stdout", "stderr"] {
            assert!(row.get(field).is_none());
        }
        assert_eq!(
            history_before.unwrap(),
            fs::read(config.data.join(runs::HISTORY_FILE)).unwrap()
        );
        assert_eq!(before.unwrap(), serde_json::to_string(&failed).unwrap());
        let again = call_as(&server, caller, "runs.get", json!({"id": id})).await;
        assert_eq!(json_of(&again), row);
        let lines = audit_lines_of(&config);
        let end = audit_half(&lines, "runs.exec", "end");
        assert_eq!(end["ok"], false);
        assert_eq!(end["error_kind"], "executed_failure");
        let events = journal_of(&bus);
        let denied = events
            .iter()
            .find(|event| event.kind == "call.denied" && event.payload["tool"] == "runs.exec")
            .expect("the journal holds the outcome");
        assert_eq!(denied.payload["reason"], "executed_failure");
        assert_eq!(denied.payload["ok"], false);
        for shared in [
            serde_json::to_string(&lines).unwrap(),
            serde_json::to_string(&events).unwrap(),
        ] {
            for private in [
                "srm_pipe_stdout_marker",
                "sk-pipe_stderr_marker",
                "late-owned-stdout",
                "late-owned-stderr",
                "\"stdout\"",
                "\"stderr\"",
                "structuredContent",
            ] {
                assert!(
                    !shared.contains(private),
                    "capture stays out of shared records: {shared}"
                );
            }
        }
        let closed = call_as(
            &server,
            caller,
            "terminal.close",
            json!({"id":session, "txn":txn}),
        )
        .await;
        assert_eq!(closed["result"]["isError"], false, "{closed}");
        let committed = call_as(&server, caller, "txn.commit", json!({"txn": txn})).await;
        assert_eq!(committed["result"]["isError"], false, "{committed}");
        let receipt = json_of(&committed);
        assert_eq!(receipt["observed"]["failures"], 1);
        assert_eq!(receipt["observed"]["refusals"], 0);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_run_that_exits_non_zero_is_a_tool_level_failure() {
        let (server, config, bus, _dir) =
            journaled_server("a_run_that_exits_non_zero_is_a_tool_level_failure");
        let scopes: Vec<String> = [
            "terminal.create",
            "terminal.close",
            "runs.exec",
            "runs.get",
            "runs.list",
            "txn.begin",
            "txn.commit",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        let caller = super::Caller::Console {
            token_id: "run-diagnostics",
            scopes: &scopes,
            allow_destructive: true,
            arrival: super::Arrival::Console,
            trace: None,
        };
        let created = call_as(
            &server,
            caller,
            "terminal.create",
            json!({"kind":"pty", "shell":"/bin/sh"}),
        )
        .await;
        assert_eq!(created["result"]["isError"], false, "{created}");
        let session = json_of(&created)["id"].as_str().unwrap().to_owned();
        let txn = txn_id_of(
            &call_as(
                &server,
                caller,
                "txn.begin",
                json!({"session":session, "purpose":"inspect failed capture"}),
            )
            .await,
        );
        let failed = call_as(&server, caller, "runs.exec", json!({"command":"sh", "args":["-c", "printf srm_diag_stdout_marker; printf sk-diag_stderr_marker >&2; exit 2"], "timeout_ms":2000, "txn":txn})).await;
        let listed = call_as(&server, caller, "runs.list", json!({"limit":5})).await;
        let closed = call_as(
            &server,
            caller,
            "terminal.close",
            json!({"id":session, "txn":txn}),
        )
        .await;
        assert_eq!(closed["result"]["isError"], false, "{closed}");
        let committed = call_as(&server, caller, "txn.commit", json!({"txn":txn})).await;
        assert_eq!(committed["result"]["isError"], false, "{committed}");
        let receipt = json_of(&committed);
        assert_eq!(receipt["observed"]["failures"], 1);
        assert_eq!(receipt["observed"]["refusals"], 0);
        assert!(failed.get("error").is_none(), "{failed}");
        assert_eq!(failed["result"]["isError"], true, "{failed}");
        assert_eq!(
            failed["result"]["content"].as_array().map(Vec::len),
            Some(1)
        );
        let rows = json_of(&listed);
        assert_eq!(
            rows.as_array().unwrap().len(),
            1,
            "the process ran before payload assertion: {failed}"
        );
        assert_eq!(rows[0]["exit_code"], 2);
        assert_eq!(rows[0]["timed_out"], false);
        let capture = &failed["result"]["structuredContent"];
        assert!(
            capture.is_object(),
            "executed runs retain structured capture: {failed}"
        );
        let keys: Vec<_> = capture
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            [
                "duration_ms",
                "exit_code",
                "history_recorded",
                "id",
                "stderr",
                "stdout",
                "timed_out",
                "truncated"
            ]
        );
        assert_eq!(capture["stdout"], "srm_diag_stdout_marker");
        assert_eq!(capture["stderr"], "sk-diag_stderr_marker");
        assert_eq!(capture["exit_code"], 2);
        assert_eq!(capture["timed_out"], false);
        assert_eq!(capture["truncated"], false);
        assert_eq!(capture["history_recorded"], true);
        let id = capture["id"].as_str().unwrap();
        let duration = capture["duration_ms"].as_u64().unwrap();
        assert_eq!(
            text_of(&failed),
            format!("runs.exec: run {id} exited 2 in {duration} ms")
        );
        assert_eq!(rows[0]["id"], capture["id"]);
        assert_eq!(rows[0]["duration_ms"], capture["duration_ms"]);
        assert!(rows[0].get("stdout").is_none() && rows[0].get("stderr").is_none());
        let lines = audit_lines_of(&config);
        assert_eq!(
            audit_half(&lines, "runs.exec", "end")["error_kind"],
            "executed_failure"
        );
        for shared in [
            serde_json::to_string(&lines).unwrap(),
            serde_json::to_string(&journal_of(&bus)).unwrap(),
        ] {
            for private in [
                "srm_diag_stdout_marker",
                "sk-diag_stderr_marker",
                "\"stdout\"",
                "\"stderr\"",
                "structuredContent",
            ] {
                assert!(!shared.contains(private), "capture stays private: {shared}");
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_run_whose_program_is_missing_is_a_tool_level_failure() {
        let device = start("mcp-runs-missing").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;

        let missing = client
            .call("runs.exec", json!({ "command": "audit5-no-such-program" }))
            .await;
        assert!(
            missing.get("error").is_none(),
            "a failed run is a tool result, not a protocol error: {missing}"
        );
        assert_eq!(missing["result"]["isError"], true, "{missing}");
        assert!(missing["result"].get("structuredContent").is_none());
        assert_eq!(
            missing["result"]["content"].as_array().map(Vec::len),
            Some(1),
            "MCP puts the reason in one text item: {missing}"
        );
        assert_eq!(
            text_of(&missing),
            "runs.exec: program not found",
            "the device's sentence, not the operating system's: {missing}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_run_killed_by_its_timeout_is_a_tool_level_failure() {
        let (server, config, bus, _dir) =
            journaled_server("a_run_killed_by_its_timeout_is_a_tool_level_failure");
        let scopes: Vec<String> = [
            "terminal.create",
            "terminal.close",
            "runs.exec",
            "runs.get",
            "runs.list",
            "txn.begin",
            "txn.commit",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        let caller = super::Caller::Console {
            token_id: "run-diagnostics",
            scopes: &scopes,
            allow_destructive: true,
            arrival: super::Arrival::Console,
            trace: None,
        };
        let created = call_as(
            &server,
            caller,
            "terminal.create",
            json!({"kind":"pty", "shell":"/bin/sh"}),
        )
        .await;
        assert_eq!(created["result"]["isError"], false, "{created}");
        let session = json_of(&created)["id"].as_str().unwrap().to_owned();
        let txn = txn_id_of(
            &call_as(
                &server,
                caller,
                "txn.begin",
                json!({"session":session, "purpose":"inspect failed capture"}),
            )
            .await,
        );
        let failed = call_as(&server, caller, "runs.exec", json!({"command":"sh", "args":["-c", "printf timeout_stdout_marker; printf timeout_stderr_marker >&2; sleep 5"], "timeout_ms":2000, "txn":txn})).await;
        let listed = call_as(&server, caller, "runs.list", json!({"limit":5})).await;
        let closed = call_as(
            &server,
            caller,
            "terminal.close",
            json!({"id":session, "txn":txn}),
        )
        .await;
        assert_eq!(closed["result"]["isError"], false, "{closed}");
        let committed = call_as(&server, caller, "txn.commit", json!({"txn":txn})).await;
        assert_eq!(committed["result"]["isError"], false, "{committed}");
        let receipt = json_of(&committed);
        assert_eq!(receipt["observed"]["failures"], 1);
        assert_eq!(receipt["observed"]["refusals"], 0);
        assert!(failed.get("error").is_none(), "{failed}");
        assert_eq!(failed["result"]["isError"], true, "{failed}");
        assert_eq!(
            failed["result"]["content"].as_array().map(Vec::len),
            Some(1)
        );
        let rows = json_of(&listed);
        assert_eq!(
            rows.as_array().unwrap().len(),
            1,
            "the process ran before payload assertion: {failed}"
        );
        assert_eq!(rows[0]["exit_code"], Value::Null);
        assert_eq!(rows[0]["timed_out"], true);
        let capture = &failed["result"]["structuredContent"];
        assert!(
            capture.is_object(),
            "executed runs retain structured capture: {failed}"
        );
        let keys: Vec<_> = capture
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            [
                "duration_ms",
                "exit_code",
                "history_recorded",
                "id",
                "stderr",
                "stdout",
                "timed_out",
                "truncated"
            ]
        );
        assert_eq!(capture["stdout"], "timeout_stdout_marker");
        assert_eq!(capture["stderr"], "timeout_stderr_marker");
        assert_eq!(capture["exit_code"], Value::Null);
        assert_eq!(capture["timed_out"], true);
        assert_eq!(capture["truncated"], false);
        assert_eq!(capture["history_recorded"], true);
        let id = capture["id"].as_str().unwrap();
        let duration = capture["duration_ms"].as_u64().unwrap();
        assert_eq!(
            text_of(&failed),
            format!("runs.exec: run {id} timed out after {duration} ms")
        );
        assert_eq!(rows[0]["id"], capture["id"]);
        assert_eq!(rows[0]["duration_ms"], capture["duration_ms"]);
        assert!(rows[0].get("stdout").is_none() && rows[0].get("stderr").is_none());
        let lines = audit_lines_of(&config);
        assert_eq!(
            audit_half(&lines, "runs.exec", "end")["error_kind"],
            "executed_failure"
        );
        for shared in [
            serde_json::to_string(&lines).unwrap(),
            serde_json::to_string(&journal_of(&bus)).unwrap(),
        ] {
            for private in [
                "timeout_stdout_marker",
                "timeout_stderr_marker",
                "\"stdout\"",
                "\"stderr\"",
                "structuredContent",
            ] {
                assert!(!shared.contains(private), "capture stays private: {shared}");
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_failed_run_keeps_bounded_capture_without_history_through_the_console_handler() {
        let (mut server, config, bus, _dir) = journaled_server("mcp-runs-console-capture");
        server.runs = Arc::new(crate::capabilities::runs::Runs::with_limits(
            &config.data,
            &config.files_root,
            crate::capabilities::runs::Limits {
                stdout_bytes: 8,
                stderr_bytes: 8,
                ..Default::default()
            },
        ));
        fs::create_dir(config.data.join(crate::capabilities::runs::HISTORY_FILE))
            .expect("a directory deterministically prevents history append");
        let scopes = vec![
            "terminal.create".to_owned(),
            "terminal.close".to_owned(),
            "runs.exec".to_owned(),
            "txn.begin".to_owned(),
            "txn.commit".to_owned(),
        ];
        let caller = super::Caller::Console {
            token_id: "run-diagnostics",
            scopes: &scopes,
            allow_destructive: true,
            arrival: super::Arrival::Console,
            trace: None,
        };
        let created = call_as(
            &server,
            caller,
            "terminal.create",
            json!({ "kind": "pty", "shell": "/bin/sh" }),
        )
        .await;
        assert_eq!(created["result"]["isError"], false, "{created}");
        let session = json_of(&created)["id"]
            .as_str()
            .expect("a session id")
            .to_owned();
        let begun = call_as(
            &server,
            caller,
            "txn.begin",
            json!({ "session": session, "purpose": "inspect bounded failed capture" }),
        )
        .await;
        let txn = txn_id_of(&begun);
        let failed = call_as(
            &server,
            caller,
            "runs.exec",
            json!({
                "command": "sh",
                "args": ["-c", "printf 0123456789; printf abcdefghij >&2; exit 2"],
                "txn": txn,
            }),
        )
        .await;
        let closed = call_as(
            &server,
            caller,
            "terminal.close",
            json!({ "id": session, "txn": txn }),
        )
        .await;
        assert_eq!(closed["result"]["isError"], false, "{closed}");
        assert!(failed.get("error").is_none(), "{failed}");
        assert_eq!(failed["result"]["isError"], true, "{failed}");
        assert_eq!(
            failed["result"]["content"].as_array().map(Vec::len),
            Some(1)
        );
        let capture = &failed["result"]["structuredContent"];
        assert!(
            capture.is_object(),
            "the Console handler retains capture: {failed}"
        );
        assert_eq!(capture.as_object().unwrap().len(), 8);
        assert_eq!(capture["stdout"], "01234567");
        assert_eq!(capture["stderr"], "abcdefgh");
        assert_eq!(capture["truncated"], true);
        assert_eq!(capture["history_recorded"], false);
        assert_eq!(capture["exit_code"], 2);
        assert_eq!(capture["timed_out"], false);
        let id = capture["id"].as_str().expect("a run id");
        assert!(!id.is_empty());
        let duration = capture["duration_ms"].as_u64().expect("a duration");
        assert_eq!(
            text_of(&failed),
            format!("runs.exec: run {id} exited 2 in {duration} ms")
        );

        let lines = audit_lines_of(&config);
        let end = audit_half(&lines, "runs.exec", "end");
        assert_eq!(end["ok"], false);
        assert_eq!(end["error_kind"], "executed_failure");
        let events = journal_of(&bus);
        let denied = events
            .iter()
            .find(|event| event.kind == "call.denied" && event.payload["tool"] == "runs.exec")
            .expect("the executed failure has an outcome event");
        assert_eq!(denied.payload["reason"], "executed_failure");
        assert_eq!(denied.payload["ok"], false);
        for shared in [
            serde_json::to_string(&lines).unwrap(),
            serde_json::to_string(&events).unwrap(),
        ] {
            for private in [
                "\"stdout\"",
                "\"stderr\"",
                "structuredContent",
                "01234567",
                "abcdefgh",
                "0123456789",
                "abcdefghij",
            ] {
                assert!(
                    !shared.contains(private),
                    "capture stays out of shared records: {shared}"
                );
            }
        }
        let committed = call_as(&server, caller, "txn.commit", json!({ "txn": txn })).await;
        assert_eq!(committed["result"]["isError"], false, "{committed}");
        let receipt = json_of(&committed);
        assert_eq!(receipt["observed"]["failures"], 1);
        assert_eq!(receipt["observed"]["refusals"], 0);
    }

    // A signal is an executed failure with capture, not a timeout or pre-spawn refusal.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_signal_ended_run_keeps_capture_without_claiming_timeout() {
        let device = start("mcp-runs-signal").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;
        let failed = client.call("runs.exec", json!({"command":"sh", "args":["-c", "printf signal_out; printf signal_err >&2; kill -TERM $$"]})).await;
        assert!(failed.get("error").is_none(), "{failed}");
        assert_eq!(failed["result"]["isError"], true, "{failed}");
        assert_eq!(
            failed["result"]["content"].as_array().map(Vec::len),
            Some(1)
        );
        let capture = &failed["result"]["structuredContent"];
        assert_eq!(capture.as_object().map(|v| v.len()), Some(8), "{failed}");
        assert_eq!(capture["stdout"], "signal_out");
        assert_eq!(capture["stderr"], "signal_err");
        assert_eq!(capture["exit_code"], Value::Null);
        assert_eq!(capture["timed_out"], false);
        assert_eq!(capture["truncated"], false);
        assert_eq!(capture["history_recorded"], true);
        let listed = client.call("runs.list", json!({"limit":5})).await;
        let rows = json_of(&listed);
        assert_eq!(rows.as_array().unwrap().len(), 1);
        assert_eq!(rows[0]["id"], capture["id"]);
        assert_eq!(rows[0]["duration_ms"], capture["duration_ms"]);
        assert_eq!(rows[0]["exit_code"], Value::Null);
        assert_eq!(rows[0]["timed_out"], false);
    }

    // A lawful admitted client call that cannot spawn must retain R27 execution truth.
    #[cfg(unix)]
    #[tokio::test]
    async fn r27_run_not_started_has_no_capture_and_reports_not_started() {
        let (server, config, bus, _dir) = journaled_server("mcp-r27-not-started");
        let scopes: Vec<String> = [
            "terminal.create",
            "terminal.close",
            "runs.exec",
            "runs.list",
            "txn.begin",
            "txn.commit",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        let caller = super::Caller::Console {
            token_id: "run-not-started",
            scopes: &scopes,
            allow_destructive: true,
            arrival: super::Arrival::Console,
            trace: None,
        };
        let created = call_as(
            &server,
            caller,
            "terminal.create",
            json!({"kind":"pty", "shell":"/bin/sh"}),
        )
        .await;
        assert_eq!(created["result"]["isError"], false, "{created}");
        let session = json_of(&created)["id"].as_str().unwrap().to_owned();
        let txn = txn_id_of(
            &call_as(
                &server,
                caller,
                "txn.begin",
                json!({"session":session, "purpose":"inspect a missing program"}),
            )
            .await,
        );
        let missing = call_as(
            &server,
            caller,
            "runs.exec",
            json!({"command":"r27-no-such-program", "txn":txn}),
        )
        .await;
        let listed = call_as(&server, caller, "runs.list", json!({"limit":5})).await;
        let closed = call_as(
            &server,
            caller,
            "terminal.close",
            json!({"id":session, "txn":txn}),
        )
        .await;
        assert_eq!(closed["result"]["isError"], false, "{closed}");
        assert!(missing.get("error").is_none(), "{missing}");
        assert_eq!(missing["result"]["isError"], true, "{missing}");
        assert_eq!(text_of(&missing), "runs.exec: program not found");
        assert!(missing["result"].get("structuredContent").is_none());
        assert_eq!(json_of(&listed), json!([]));
        assert!(!config.data.join(runs::HISTORY_FILE).exists());
        let lines = audit_lines_of(&config);
        assert_eq!(
            audit_half(&lines, "runs.exec", "end")["error_kind"],
            "run_not_started"
        );
        let events = journal_of(&bus);
        let outcome = events
            .iter()
            .find(|event| event.kind == "call.denied" && event.payload["tool"] == "runs.exec")
            .unwrap();
        assert_eq!(outcome.payload["reason"], "run_not_started");
        let committed = call_as(&server, caller, "txn.commit", json!({"txn":txn})).await;
        assert_eq!(committed["result"]["isError"], false, "{committed}");
        let receipt = json_of(&committed);
        assert_eq!(receipt["observed"]["failures"], 1);
        assert_eq!(receipt["observed"]["refusals"], 0);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_malformed_run_request_keeps_the_error_envelope() {
        let device = start("mcp-runs-malformed").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;

        let malformed = client.call("runs.exec", json!({ "command": 7 })).await;
        assert!(
            malformed.get("result").is_none(),
            "a malformed request is a protocol error, not a tool result: {malformed}"
        );
        assert_eq!(
            malformed["error"]["code"],
            json!(-32602),
            "invalid params is JSON-RPC's protocol code: {malformed}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_pty_session_round_trips_through_mcp() {
        let device = start("mcp-pty-round-trip").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;

        let created = client
            .call(
                "terminal.create",
                json!({ "kind": "pty", "shell": "/bin/sh", "rows": 24, "cols": 80 }),
            )
            .await;
        assert_eq!(created["result"]["isError"], false, "{created}");
        let created: Value = serde_json::from_str(text_of(&created)).expect("create is JSON");
        assert_eq!(created["kind"], "pty", "create reports the kind it started");
        assert_eq!(created["shell"], "/bin/sh");
        let id = created["id"]
            .as_str()
            .expect("create answers the id")
            .to_owned();

        // The device is the only writer of state.json: a live session is in it immediately.
        let saved: Value = serde_json::from_str(
            &fs::read_to_string(device.config.data.join("state.json"))
                .expect("the create wrote the state document"),
        )
        .expect("the state document is JSON");
        assert!(
            saved["sessions"]
                .as_array()
                .expect("sessions is an array")
                .iter()
                .any(|row| row["id"].as_str() == Some(id.as_str())
                    && row["kind"] == "pty"
                    && row["state"] == "attached"),
            "the live session is in the state document: {saved}"
        );

        // The command's text does not contain its output (`SUMMRISE$((6*7))`), so finding
        // `SUMMRISE42` proves the shell executed it rather than the PTY echoing it.
        let written = client
            .call(
                "terminal.write",
                json!({ "id": id, "data": "echo SUMMRISE$((6*7))\n" }),
            )
            .await;
        assert_eq!(written["result"]["isError"], false, "{written}");

        let deadline = Instant::now() + Duration::from_secs(10);
        let mut cursor = 0u64;
        let mut output = String::new();
        while Instant::now() < deadline {
            let read = client
                .call("terminal.read", json!({ "id": id, "cursor": cursor }))
                .await;
            assert_eq!(read["result"]["isError"], false, "{read}");
            let body: Value = serde_json::from_str(text_of(&read)).expect("read is JSON");
            assert_eq!(
                body["alive"], true,
                "a live session says it is alive: {body}"
            );
            assert_eq!(
                body["exit_code"],
                Value::Null,
                "a live session has no exit code: {body}"
            );
            assert_eq!(
                body["signal"],
                Value::Null,
                "a live session ended on no signal: {body}"
            );
            output.push_str(body["data"].as_str().expect("data is a string"));
            let next = body["cursor"].as_u64().expect("cursor is a number");
            assert!(next >= cursor, "a cursor never moves backwards");
            cursor = next;
            if output.contains("SUMMRISE42") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            output.contains("SUMMRISE42"),
            "the shell's output arrives through MCP: {output:?}"
        );

        // `limit` pages the retained tail through the tool surface: a page is capped, its cursor
        // advances by exactly its bytes, and the next page continues where it ended.
        let first = client
            .call(
                "terminal.read",
                json!({ "id": id, "cursor": 0, "limit": 3 }),
            )
            .await;
        assert_eq!(first["result"]["isError"], false, "{first}");
        let first: Value = serde_json::from_str(text_of(&first)).expect("read is JSON");
        let first_data = first["data"]
            .as_str()
            .expect("data is a string")
            .as_bytes()
            .to_vec();
        let first_bytes = BASE64
            .decode(first["data_base64"].as_str().expect("base64 is a string"))
            .expect("the page's bytes are base64");
        assert_eq!(first_bytes, first_data);
        assert_eq!(first_data.len(), 3, "the page is exactly the cap: {first}");
        assert_eq!(
            first["cursor"],
            json!(3),
            "the page's cursor advances by its bytes: {first}"
        );

        let second = client
            .call(
                "terminal.read",
                json!({ "id": id, "cursor": 3, "limit": 3 }),
            )
            .await;
        assert_eq!(second["result"]["isError"], false, "{second}");
        let second: Value = serde_json::from_str(text_of(&second)).expect("read is JSON");
        let second_data = second["data"]
            .as_str()
            .expect("data is a string")
            .as_bytes()
            .to_vec();
        assert_eq!(
            second["cursor"],
            json!(6),
            "the second page continues from the first: {second}"
        );

        // No limit is unchanged: the whole retained tail, ending at the stream end, and the pages
        // it contains are its prefix.
        let whole = client
            .call("terminal.read", json!({ "id": id, "cursor": 0 }))
            .await;
        assert_eq!(whole["result"]["isError"], false, "{whole}");
        let whole: Value = serde_json::from_str(text_of(&whole)).expect("read is JSON");
        let whole_data = whole["data"]
            .as_str()
            .expect("data is a string")
            .as_bytes()
            .to_vec();
        let mut pages = first_data;
        pages.extend_from_slice(&second_data);
        assert!(
            whole_data.starts_with(&pages),
            "the pages are the start of the no-limit answer"
        );
        assert_eq!(
            whole["cursor"].as_u64(),
            Some(whole_data.len() as u64),
            "a no-limit read from the retained start ends at the stream end: {whole}"
        );

        // A zero page would answer nothing at the same cursor forever; it is refused as an
        // argument, not answered as an empty page a paging loop could spin on.
        let zero = client
            .call(
                "terminal.read",
                json!({ "id": id, "cursor": 0, "limit": 0 }),
            )
            .await;
        assert_eq!(
            zero["error"]["code"],
            json!(-32602),
            "a zero limit is an argument error: {zero}"
        );
        assert!(
            zero["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("at least 1")),
            "the sentence names the rule: {zero}"
        );

        let resized = client
            .call(
                "terminal.resize",
                json!({ "id": id, "rows": 40, "cols": 120 }),
            )
            .await;
        assert_eq!(resized["result"]["isError"], false, "{resized}");
        let resized: Value = serde_json::from_str(text_of(&resized)).expect("resize is JSON");
        assert_eq!(resized["rows"], 40);
        assert_eq!(resized["cols"], 120);

        let listed = client.call("terminal.list", json!({})).await;
        let sessions: Value = serde_json::from_str(text_of(&listed)).expect("list is JSON");
        let session = sessions
            .as_array()
            .and_then(|sessions| sessions.first())
            .unwrap_or_else(|| panic!("the live session is listed: {sessions}"));
        assert_eq!(session["id"], id);
        assert_eq!(session["kind"], "pty", "the list names the session's kind");
        assert!(
            session["started_at_ms"]
                .as_u64()
                .is_some_and(|started| started > 0),
            "the list names when the session started: {session}"
        );
        assert_eq!(
            session.as_object().expect("a list row is an object").len(),
            5,
            "the list row is exactly {{id, kind, started_at_ms, holder, goal}}: {session}"
        );
        assert_eq!(
            session["holder"],
            json!({ "kind": "install", "token_id": null }),
            "the install door opened this session: {session}"
        );
        assert!(session["goal"].is_null(), "no goal was declared: {session}");
        let closed = client.call("terminal.close", json!({ "id": id })).await;
        assert_eq!(closed["result"]["isError"], false, "{closed}");
        let closed: Value = serde_json::from_str(text_of(&closed)).expect("close is JSON");
        assert_eq!(
            closed["txn_aborted"]
                .as_str()
                .expect("close names the aborted transaction"),
            client
                .session_txns
                .get(&id)
                .map(String::as_str)
                .expect("the session transaction is cached"),
            "close reports the session transaction it aborted: {closed}"
        );

        let listed = client.call("terminal.list", json!({})).await;
        let sessions: Value = serde_json::from_str(text_of(&listed)).expect("list is JSON");
        assert_eq!(sessions, json!([]), "a closed session is not listed");

        let saved: Value = serde_json::from_str(
            &fs::read_to_string(device.config.data.join("state.json"))
                .expect("the close updated the state document"),
        )
        .expect("the state document is JSON");
        assert_eq!(
            saved["sessions"],
            json!([]),
            "a closed session's row is gone: {saved}"
        );

        let after = client
            .call("terminal.read", json!({ "id": id, "cursor": cursor }))
            .await;
        assert_eq!(after["result"]["isError"], true, "{after}");
        assert!(
            text_of(&after).contains("txn_ended"),
            "close aborted the session transaction, so its next tagged call is refused as ended: {after}"
        );
    }

    /// One tools/call as a named door, for the tests that exercise attribution rather than HTTP.
    async fn call_as(
        server: &super::DeviceServer,
        caller: super::Caller<'_>,
        name: &str,
        arguments: Value,
    ) -> Value {
        server
            .handle(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 5,
                    "method": "tools/call",
                    "params": { "name": name, "arguments": arguments }
                }),
                caller,
            )
            .await
    }

    #[tokio::test]
    async fn a_session_records_the_door_that_opened_it() {
        let (server, _config, _dir) = console_server("mcp-session-holder-doors");
        let scopes = vec![
            "terminal.create".to_owned(),
            "terminal.list".to_owned(),
            "terminal.close".to_owned(),
            "txn.begin".to_owned(),
        ];
        let grant = summrise_core::grant::Grant {
            device_id: "ab".repeat(32),
            tools: scopes.clone(),
            expires_at_ms: (crate::http::now_ms() + 60_000) as u64,
            allow_destructive: true,
            nonce: String::new(),
            grant_epoch: 0,
        };
        let console = super::Caller::Console {
            token_id: "operator",
            scopes: &scopes,
            allow_destructive: true,
            arrival: super::Arrival::Console,
            trace: None,
        };
        let token = super::Caller::Console {
            token_id: "tok-7f",
            scopes: &scopes,
            allow_destructive: true,
            arrival: super::Arrival::Console,
            trace: None,
        };
        let grant_door = super::Caller::Granted {
            grant: &grant,
            arrival: super::Arrival::Console,
            peer: None,
            trace: None,
        };
        let mesh = super::Caller::Granted {
            grant: &grant,
            arrival: super::Arrival::Mesh,
            peer: None,
            trace: None,
        };

        let doors: [(&str, super::Caller<'_>, &str, Option<&str>); 5] = [
            ("install", super::Caller::Owner, "install", None),
            ("console", console, "console", Some("operator")),
            ("token", token, "token", Some("tok-7f")),
            ("grant", grant_door, "grant", None),
            ("mesh", mesh, "mesh", None),
        ];
        for (door, caller, kind, token_id) in doors {
            let created =
                call_as(&server, caller, "terminal.create", json!({ "kind": "pty" })).await;
            assert_eq!(created["result"]["isError"], false, "{door}: {created}");
            let created: Value = serde_json::from_str(text_of(&created)).expect("create is JSON");
            let id = created["id"].as_str().expect("a session id").to_owned();

            let listed = call_as(&server, caller, "terminal.list", json!({})).await;
            assert_eq!(listed["result"]["isError"], false, "{door}: {listed}");
            let sessions: Value = serde_json::from_str(text_of(&listed)).expect("list is JSON");
            let session = sessions
                .as_array()
                .and_then(|sessions| sessions.iter().find(|session| session["id"] == id.as_str()))
                .unwrap_or_else(|| panic!("{door}: the new session is listed: {sessions}"));
            assert_eq!(session["holder"]["kind"], kind, "{door}: {session}");
            assert_eq!(
                session["holder"]["token_id"],
                json!(token_id),
                "{door}: {session}"
            );

            let begun = call_as(
                &server,
                caller,
                "txn.begin",
                json!({ "session": id.as_str(), "purpose": "close the session this test opened" }),
            )
            .await;
            assert_eq!(begun["result"]["isError"], false, "{door}: {begun}");

            let closed = call_as(
                &server,
                caller,
                "terminal.close",
                json!({ "id": id.as_str() }),
            )
            .await;
            assert_eq!(closed["result"]["isError"], false, "{door}: {closed}");
        }
    }

    #[tokio::test]
    async fn a_goal_round_trips_and_clears_through_the_goal_tool() {
        let (server, _config, _dir) = console_server("mcp-goal-tool");
        let created = tools_call(&server, "terminal.create", json!({ "kind": "pty" })).await;
        assert_eq!(created["result"]["isError"], false, "{created}");
        let created: Value = serde_json::from_str(text_of(&created)).expect("create is JSON");
        let id = created["id"].as_str().expect("a session id").to_owned();

        let set = tools_call(
            &server,
            "terminal.goal",
            json!({ "id": id, "action": "set", "goal": "  ship the spine  " }),
        )
        .await;
        assert_eq!(set["result"]["isError"], false, "{set}");
        let answer: Value = serde_json::from_str(text_of(&set)).expect("goal is JSON");
        assert_eq!(answer["id"], id);
        assert_eq!(
            answer["goal"]["text"], "ship the spine",
            "the answer holds the sentence as stored: {answer}"
        );
        assert_eq!(
            answer["goal"]["by"],
            json!({ "kind": "install", "token_id": null }),
            "the caller that wrote it is its author: {answer}"
        );
        assert!(
            answer["goal"]["at_ms"].as_i64().is_some_and(|at| at > 0),
            "the goal carries when it was written: {answer}"
        );

        let listed = tools_call(&server, "terminal.list", json!({})).await;
        let sessions: Value = serde_json::from_str(text_of(&listed)).expect("list is JSON");
        assert_eq!(
            sessions[0]["goal"]["text"], "ship the spine",
            "the list answers the recorded goal: {sessions}"
        );

        let cleared = tools_call(
            &server,
            "terminal.goal",
            json!({ "id": id, "action": "clear" }),
        )
        .await;
        assert_eq!(cleared["result"]["isError"], false, "{cleared}");
        let answer: Value = serde_json::from_str(text_of(&cleared)).expect("goal is JSON");
        assert!(
            answer["goal"].is_null(),
            "clearing answers absence: {answer}"
        );

        let listed = tools_call(&server, "terminal.list", json!({})).await;
        let sessions: Value = serde_json::from_str(text_of(&listed)).expect("list is JSON");
        assert!(
            sessions[0]["goal"].is_null(),
            "the cleared goal is gone from the list: {sessions}"
        );

        let bad = tools_call(
            &server,
            "terminal.goal",
            json!({ "id": id, "action": "set", "goal": "a\nb" }),
        )
        .await;
        assert_eq!(
            bad["error"]["code"],
            json!(-32602),
            "a goal that is not one sentence is an argument error: {bad}"
        );
        let clear_with_goal = tools_call(
            &server,
            "terminal.goal",
            json!({ "id": id, "action": "clear", "goal": "still here" }),
        )
        .await;
        assert_eq!(
            clear_with_goal["error"]["code"],
            json!(-32602),
            "clear takes no goal: {clear_with_goal}"
        );

        let closed = tools_call(&server, "terminal.close", json!({ "id": id })).await;
        assert_eq!(closed["result"]["isError"], false, "{closed}");
    }

    #[tokio::test]
    async fn an_ssh_session_round_trips_through_mcp() {
        use std::time::{Duration, Instant};

        use crate::capabilities::ssh::test_support::TestServer;

        let server = TestServer::start_password("mcp-password").await;
        let device = start("mcp-ssh-round-trip").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;

        let created = client
            .call(
                "terminal.create",
                json!({
                    "kind": "ssh",
                    "host": "127.0.0.1",
                    "port": server.port(),
                    "user": "tester",
                    "auth": { "kind": "password", "password": "mcp-password" },
                    "rows": 24,
                    "cols": 80,
                }),
            )
            .await;
        assert_eq!(created["result"]["isError"], false, "{created}");
        let created: Value = serde_json::from_str(text_of(&created)).expect("create is JSON");
        assert_eq!(created["kind"], "ssh", "create reports the kind it started");
        assert_eq!(
            created["shell"],
            format!("tester@127.0.0.1:{}", server.port()),
            "the label names the remote target"
        );
        let id = created["id"]
            .as_str()
            .expect("create answers the id")
            .to_owned();

        // The first connection pinned the host key in the device's own data directory.
        let known = fs::read_to_string(device.config.data.join("known_hosts.json"))
            .expect("the first SSH connection wrote the known-hosts store");
        assert!(
            known.contains(server.fingerprint()),
            "the store pins the key the device checked: {known}"
        );

        let saved: Value = serde_json::from_str(
            &fs::read_to_string(device.config.data.join("state.json"))
                .expect("the create wrote the state document"),
        )
        .expect("the state document is JSON");
        assert!(
            saved["sessions"]
                .as_array()
                .expect("sessions is an array")
                .iter()
                .any(|row| row["id"].as_str() == Some(id.as_str())
                    && row["kind"] == "ssh"
                    && row["state"] == "attached"),
            "the live SSH session is in the state document: {saved}"
        );

        let written = client
            .call(
                "terminal.write",
                json!({ "id": id, "data": "echo MCP-SSH-MARK\n" }),
            )
            .await;
        assert_eq!(written["result"]["isError"], false, "{written}");

        let deadline = Instant::now() + Duration::from_secs(10);
        let mut cursor = 0u64;
        let mut output = String::new();
        while Instant::now() < deadline {
            let read = client
                .call("terminal.read", json!({ "id": id, "cursor": cursor }))
                .await;
            assert_eq!(read["result"]["isError"], false, "{read}");
            let body: Value = serde_json::from_str(text_of(&read)).expect("read is JSON");
            output.push_str(body["data"].as_str().expect("data is a string"));
            cursor = body["cursor"].as_u64().expect("cursor is a number");
            if output.contains("MCP-SSH-MARK") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            output.contains("MCP-SSH-MARK"),
            "the remote output arrives through MCP: {output:?}"
        );

        let resized = client
            .call(
                "terminal.resize",
                json!({ "id": id, "rows": 40, "cols": 120 }),
            )
            .await;
        assert_eq!(resized["result"]["isError"], false, "{resized}");

        let listed = client.call("terminal.list", json!({})).await;
        let sessions: Value = serde_json::from_str(text_of(&listed)).expect("list is JSON");
        let session = sessions
            .as_array()
            .and_then(|sessions| sessions.first())
            .unwrap_or_else(|| panic!("the live session is listed: {sessions}"));
        assert_eq!(session["id"], id);
        assert_eq!(session["kind"], "ssh", "the list names the session's kind");

        let closed = client.call("terminal.close", json!({ "id": id })).await;
        assert_eq!(closed["result"]["isError"], false, "{closed}");
        let listed = client.call("terminal.list", json!({})).await;
        let sessions: Value = serde_json::from_str(text_of(&listed)).expect("list is JSON");
        assert_eq!(sessions, json!([]), "a closed session is not listed");

        server.stop().await;
    }

    #[tokio::test]
    async fn creating_an_unimplemented_session_kind_is_a_typed_refusal() {
        let device = start("mcp-terminal-kind").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;

        let refused = client
            .call("terminal.create", json!({ "kind": "telnet" }))
            .await;

        assert!(
            refused.get("error").is_none(),
            "the call routed to the capability, so the refusal is a tool result: {refused}"
        );
        assert_eq!(refused["result"]["isError"], true, "{refused}");
        let refusal = text_of(&refused);
        assert!(
            refusal.contains("not supported"),
            "the refusal is the capability's typed not-supported error: {refusal:?}"
        );
        assert!(
            refusal.contains("telnet")
                && refusal.contains("pty")
                && refusal.contains("ssh")
                && refusal.contains("serial"),
            "it names the kind it refused and the kinds it supports: {refusal:?}"
        );
        assert!(
            audit_lines(&device)
                .iter()
                .filter(|line| line["event"] == "end")
                .all(|line| line["ok"] == false && line["error_kind"] == "refused"),
            "the refusal is audited as a refused call"
        );
    }

    #[tokio::test]
    async fn an_ssh_create_missing_its_target_is_an_arguments_error() {
        let device = start("mcp-terminal-ssh-args").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;

        // A missing field is malformed arguments, so it is a JSON-RPC invalid-params error rather
        // than a tool result: nothing reached the capability.
        let refused = client
            .call("terminal.create", json!({ "kind": "ssh" }))
            .await;
        assert_eq!(refused["error"]["code"], -32602, "{refused}");
        let refusal = refused["error"]["message"]
            .as_str()
            .expect("the error has a message");
        assert!(
            refusal.contains("host is required"),
            "the refusal names the missing field: {refusal:?}"
        );
        assert!(
            refusal.contains("kind is ssh"),
            "the refusal names the kind that needs it: {refusal:?}"
        );

        let with_pty_shell = client
            .call(
                "terminal.create",
                json!({ "kind": "ssh", "shell": "/bin/sh" }),
            )
            .await;
        assert_eq!(with_pty_shell["error"]["code"], -32602, "{with_pty_shell}");

        // A pty cannot be given the remote half's fields: ignoring them would make a typo look
        // like a successful local session.
        let pty_with_host = client
            .call(
                "terminal.create",
                json!({ "kind": "pty", "host": "example.test" }),
            )
            .await;
        assert_eq!(pty_with_host["error"]["code"], -32602, "{pty_with_host}");
    }

    #[tokio::test]
    async fn a_serial_create_requires_a_port_path_and_keeps_the_kinds_apart() {
        let device = start("mcp-terminal-serial-args").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;

        // An absent port names the field and the kind that needs it.
        let missing = client
            .call("terminal.create", json!({ "kind": "serial" }))
            .await;
        assert_eq!(missing["error"]["code"], -32602, "{missing}");
        let refusal = missing["error"]["message"]
            .as_str()
            .expect("the error has a message");
        assert!(
            refusal.contains("port is required") && refusal.contains("kind is serial"),
            "the refusal names the missing field and its kind: {refusal:?}"
        );

        // A serial port is a path, never a TCP port number.
        let numeric = client
            .call("terminal.create", json!({ "kind": "serial", "port": 22 }))
            .await;
        assert_eq!(numeric["error"]["code"], -32602, "{numeric}");
        let refusal = numeric["error"]["message"]
            .as_str()
            .expect("the error has a message");
        assert!(
            refusal.contains("port path as a string"),
            "the refusal says what a serial port is: {refusal:?}"
        );

        // The serial framing fields are not silently ignored on a kind that has no serial line.
        for kind in ["pty", "ssh"] {
            let framed = client
                .call("terminal.create", json!({ "kind": kind, "baud": 9600 }))
                .await;
            assert_eq!(framed["error"]["code"], -32602, "{kind}: {framed}");
            let refusal = framed["error"]["message"]
                .as_str()
                .expect("the error has a message");
            assert!(
                refusal.contains("for kind serial"),
                "{kind}'s refusal says where the framing belongs: {refusal:?}"
            );
        }

        // An absent path is the capability's typed refusal, not an arguments error: the call
        // reached the serial backend, which is where the OS message lives.
        let absent = device.config.data.join("no-such-serial-port");
        let absent = absent.to_str().expect("the fixture path is UTF-8");
        let refused = client
            .call(
                "terminal.create",
                json!({ "kind": "serial", "port": absent }),
            )
            .await;
        assert_eq!(refused["result"]["isError"], true, "{refused}");
        let refusal = text_of(&refused);
        assert!(
            refusal.contains(absent) && refusal.contains("could not be opened"),
            "the refusal names the port and keeps the OS report: {refusal:?}"
        );
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_serial_session_round_trips_through_mcp() {
        use std::time::{Duration, Instant};

        use nix::poll::{poll, PollFd, PollFlags};

        let device = start("mcp-serial-round-trip").await;
        let pair = nix::pty::openpty(None, None).expect("a pty pair is created");
        let path = nix::unistd::ttyname(pair.slave).expect("the pty slave has a path");
        let port = path.to_str().expect("the pty path is UTF-8").to_owned();
        let mut client = Client::authorized(&device);
        client.initialize().await;

        let created = client
            .call(
                "terminal.create",
                json!({
                    "kind": "serial",
                    "port": port,
                    "baud": 115200,
                    "parity": "none",
                    "data_bits": 8,
                    "stop_bits": 1,
                }),
            )
            .await;
        assert_eq!(created["result"]["isError"], false, "{created}");
        let created: Value = serde_json::from_str(text_of(&created)).expect("create is JSON");
        assert_eq!(
            created["kind"], "serial",
            "create reports the kind it started"
        );
        assert_eq!(created["shell"], port, "the label names the port it opened");
        let id = created["id"]
            .as_str()
            .expect("create answers the id")
            .to_owned();

        let saved: Value = serde_json::from_str(
            &fs::read_to_string(device.config.data.join("state.json"))
                .expect("the create wrote the state document"),
        )
        .expect("the state document is JSON");
        assert!(
            saved["sessions"]
                .as_array()
                .expect("sessions is an array")
                .iter()
                .any(|row| row["id"].as_str() == Some(id.as_str())
                    && row["kind"] == "serial"
                    && row["state"] == "attached"),
            "the live serial session is in the state document: {saved}"
        );

        // Device -> line: the bytes written through MCP reach the far end of the pty.
        let written = client
            .call(
                "terminal.write",
                json!({ "id": id, "data": "MCP-SERIAL-DOWN\n" }),
            )
            .await;
        assert_eq!(written["result"]["isError"], false, "{written}");
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut received = Vec::new();
        while Instant::now() < deadline
            && !String::from_utf8_lossy(&received).contains("MCP-SERIAL-DOWN")
        {
            let mut fds = [PollFd::new(pair.master, PollFlags::POLLIN)];
            if poll(&mut fds, 100).expect("polling the pty master") == 0 {
                continue;
            }
            let mut buffer = [0u8; 256];
            let read =
                nix::unistd::read(pair.master, &mut buffer).expect("the far end reads the line");
            received.extend_from_slice(&buffer[..read]);
        }
        assert!(
            String::from_utf8_lossy(&received).contains("MCP-SERIAL-DOWN"),
            "the session's write reached the line: {:?}",
            String::from_utf8_lossy(&received)
        );

        // Line -> device: the far end's answer arrives through terminal.read.
        nix::unistd::write(pair.master, b"MCP-SERIAL-UP\n").expect("the far end writes the line");
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut cursor = 0u64;
        let mut output = String::new();
        while Instant::now() < deadline {
            let read = client
                .call("terminal.read", json!({ "id": id, "cursor": cursor }))
                .await;
            assert_eq!(read["result"]["isError"], false, "{read}");
            let body: Value = serde_json::from_str(text_of(&read)).expect("read is JSON");
            output.push_str(body["data"].as_str().expect("data is a string"));
            cursor = body["cursor"].as_u64().expect("cursor is a number");
            if output.contains("MCP-SERIAL-UP") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            output.contains("MCP-SERIAL-UP"),
            "the line's answer arrives through MCP: {output:?}"
        );

        // A serial line has no window; a uniform client's resize is a successful no-op, not an
        // error it would have to special-case.
        let resized = client
            .call(
                "terminal.resize",
                json!({ "id": id, "rows": 40, "cols": 120 }),
            )
            .await;
        assert_eq!(resized["result"]["isError"], false, "{resized}");
        let resized: Value = serde_json::from_str(text_of(&resized)).expect("resize is JSON");
        assert_eq!(resized["rows"], 40);
        assert_eq!(resized["cols"], 120);

        let listed = client.call("terminal.list", json!({})).await;
        let sessions: Value = serde_json::from_str(text_of(&listed)).expect("list is JSON");
        let session = sessions
            .as_array()
            .and_then(|sessions| sessions.first())
            .unwrap_or_else(|| panic!("the live session is listed: {sessions}"));
        assert_eq!(session["id"], id);
        assert_eq!(
            session["kind"], "serial",
            "the list names the session's kind"
        );

        let closed = client.call("terminal.close", json!({ "id": id })).await;
        assert_eq!(closed["result"]["isError"], false, "{closed}");
        let closed: Value = serde_json::from_str(text_of(&closed)).expect("close is JSON");
        assert_eq!(
            closed["txn_aborted"]
                .as_str()
                .expect("close names the aborted transaction"),
            client
                .session_txns
                .get(&id)
                .map(String::as_str)
                .expect("the session transaction is cached"),
            "close reports the session transaction it aborted: {closed}"
        );
        let listed = client.call("terminal.list", json!({})).await;
        let sessions: Value = serde_json::from_str(text_of(&listed)).expect("list is JSON");
        assert_eq!(sessions, json!([]), "a closed session is not listed");

        let after = client
            .call("terminal.read", json!({ "id": id, "cursor": cursor }))
            .await;
        assert_eq!(after["result"]["isError"], true, "{after}");
        assert!(
            text_of(&after).contains("txn_ended"),
            "close aborted the session transaction, so its next tagged call is refused as ended: {after}"
        );

        let _ = nix::unistd::close(pair.master);
        let _ = nix::unistd::close(pair.slave);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn browser_tools_round_trip_through_mcp() {
        if browser::chrome_or_skip().is_none() {
            return;
        }
        let _gate = browser::launch_gate().await;

        let device = start("mcp-browser-round-trip").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;

        let created = client
            .call(
                "terminal.create",
                json!({"kind": "pty", "shell": "/bin/cat"}),
            )
            .await;
        assert_eq!(created["result"]["isError"], false, "{created}");
        let created: Value = serde_json::from_str(text_of(&created)).expect("create is JSON");
        let session = created["id"]
            .as_str()
            .expect("create answers a session")
            .to_owned();
        let begun = client
            .call_raw(
                "txn.begin",
                json!({"session": session, "purpose": "own a browser tab"}),
            )
            .await;
        let txn = txn_id_of(&begun);
        let opened = client
            .call_raw(
                "browser.open",
                json!({"url": "data:text/html,<title>SUMMRISE_MCP_TITLE</title>", "txn": txn}),
            )
            .await;
        assert_eq!(opened["result"]["isError"], false, "{opened}");
        let opened: Value = serde_json::from_str(text_of(&opened)).expect("open is JSON");
        let target = opened["target"]
            .as_str()
            .expect("open answers the target")
            .to_owned();

        let owned = device
            .browser
            .list_for_session(Some(&session))
            .await
            .expect("the Session-owned list reads");
        assert!(owned.iter().any(|entry| entry.id == target));
        let machine = device
            .browser
            .list_for_session(None)
            .await
            .expect("the Machine list reads");
        assert!(!machine.iter().any(|entry| entry.id == target));

        let evaluated = client
            .call(
                "browser.eval",
                json!({ "target": target, "expression": "document.title" }),
            )
            .await;
        let evaluated: Value = serde_json::from_str(text_of(&evaluated)).expect("eval is JSON");
        assert_eq!(evaluated["type"], "string");
        assert_eq!(evaluated["value"], "SUMMRISE_MCP_TITLE");

        let listed = client.call("browser.list", json!({})).await;
        let targets: Value = serde_json::from_str(text_of(&listed)).expect("list is JSON");
        assert!(
            targets
                .as_array()
                .expect("a list is an array")
                .iter()
                .any(|entry| entry["id"] == target.as_str() && entry["type"] == "page"),
            "the opened tab is listed: {targets}"
        );

        let captured = client
            .call("browser.screenshot", json!({ "target": target }))
            .await;
        let captured: Value = serde_json::from_str(text_of(&captured)).expect("shot is JSON");
        assert_eq!(captured["format"], "png");
        assert!(
            captured["data"]
                .as_str()
                .is_some_and(|data| data.starts_with("iVBORw0KGgo")),
            "the screenshot is base64 PNG"
        );
        assert!(
            captured["bytes"].as_u64().is_some_and(|bytes| bytes > 100),
            "a real screenshot is more than 100 bytes: {captured}"
        );

        let closed = client
            .call("browser.close", json!({ "target": target }))
            .await;
        assert_eq!(closed["result"]["isError"], false, "{closed}");

        let stopped = client.call("browser.shutdown", json!({})).await;
        let stopped: Value = serde_json::from_str(text_of(&stopped)).expect("shutdown is JSON");
        assert_eq!(stopped["stopped"], true, "shutdown stopped the browser");
    }

    // Linux: the stopped state is observed through `/proc/<pid>/stat`. The bound itself is portable;
    // the observation is not.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_stalled_pty_write_is_bounded_and_the_api_keeps_answering() {
        use nix::sys::signal::{kill, Signal};
        use nix::unistd::Pid;

        let device = start_with_limits(
            "mcp-pty-write-stall",
            terminal::Limits {
                write_timeout_ms: 250,
                ..terminal::Limits::default()
            },
        )
        .await;
        let mut client = Client::authorized(&device);
        client.initialize().await;

        let created = client
            .call(
                "terminal.create",
                json!({ "kind": "pty", "shell": "/bin/sh" }),
            )
            .await;
        assert_eq!(created["result"]["isError"], false, "{created}");
        let created: Value = serde_json::from_str(text_of(&created)).expect("create is JSON");
        let id = created["id"]
            .as_str()
            .expect("create answers the id")
            .to_owned();

        // `terminal.list` reports no pid by design, so the shell names itself through the session
        // it serves; the echoed command's `$$` is skipped because it is not a number.
        let pid = session_pid(&mut client, &id).await;
        kill(Pid::from_raw(pid), Signal::SIGSTOP).expect("the shell is stopped");
        // Wait for the stop to be observable before the write: a signal is delivered asynchronously,
        // and a shell still running for a few more instructions could drain the input.
        let mut stopped = false;
        for _ in 0..100 {
            let stat = fs::read_to_string(format!("/proc/{pid}/stat"))
                .expect("the stopped shell's stat is readable");
            let state = stat
                .rsplit_once(')')
                .expect("a stat line has a comm")
                .1
                .split_whitespace()
                .next()
                .expect("a stat line has a state");
            if state == "T" {
                stopped = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(stopped, "the shell is stopped before the write");

        // The PTY's buffered input path may absorb the whole megabyte inside the shortened bound, or
        // the bound may fire first. Both are valid; what must never pass is a call that hangs, so
        // the write and the health probe share a wall-clock deadline.
        let started = Instant::now();
        let data = "x".repeat(1024 * 1024);
        let write = client.call("terminal.write", json!({ "id": id, "data": data }));
        let health_url = format!("{}/api/health", device.mcp_url.trim_end_matches("/mcp"));
        let health = async {
            // Let the write handler take its blocking task first; after 100 ms the write is either
            // still in flight or already done, and health must answer either way.
            tokio::time::sleep(Duration::from_millis(100)).await;
            tokio::time::timeout(Duration::from_secs(2), reqwest::get(&health_url))
                .await
                .expect("health answers while or after the write")
                .expect("the health request completes")
        };
        let (message, response) = tokio::time::timeout(Duration::from_secs(6), async {
            tokio::join!(write, health)
        })
        .await
        .expect("a stalled write must return, not hang");
        assert!(
            started.elapsed() < Duration::from_secs(6),
            "the call is bounded, not tied to the shell's throughput: {:?}",
            started.elapsed()
        );

        assert!(
            response.status().is_success(),
            "the device still serves /api/health around a stalled write: {}",
            response.status()
        );
        match message["result"]["isError"].as_bool() {
            Some(true) => {
                let refusal = text_of(&message);
                assert!(
                    refusal.contains("did not finish") || refusal.contains("still blocked"),
                    "a refusal is the typed write error: {message}"
                );
                assert!(
                    refusal.contains(&id),
                    "the refusal names the session: {message}"
                );
            }
            Some(false) => {
                let body: Value =
                    serde_json::from_str(text_of(&message)).expect("a write result is JSON");
                assert_eq!(
                    body["written"],
                    1024 * 1024,
                    "a completed write reports every byte it accepted: {message}"
                );
            }
            other => panic!("a tool result is an isError boolean, not {other:?}: {message}"),
        }

        // Resume the shell so any parked task can finish, then close the session.
        kill(Pid::from_raw(pid), Signal::SIGCONT).expect("the shell resumes");
        let closed = client.call("terminal.close", json!({ "id": id })).await;
        assert_eq!(closed["result"]["isError"], false, "{closed}");
    }

    #[cfg(target_os = "linux")]
    async fn session_pid(client: &mut Client, id: &str) -> i32 {
        let written = client
            .call(
                "terminal.write",
                json!({ "id": id, "data": "echo PID=$$\n" }),
            )
            .await;
        assert_eq!(written["result"]["isError"], false, "{written}");

        let deadline = Instant::now() + Duration::from_secs(10);
        let mut cursor = 0u64;
        let mut output = String::new();
        while Instant::now() < deadline {
            let read = client
                .call("terminal.read", json!({ "id": id, "cursor": cursor }))
                .await;
            assert_eq!(read["result"]["isError"], false, "{read}");
            let body: Value = serde_json::from_str(text_of(&read)).expect("read is JSON");
            output.push_str(body["data"].as_str().expect("data is a string"));
            cursor = body["cursor"].as_u64().expect("cursor is a number");
            if let Some(pid) = first_number_after(&output, "PID=") {
                return pid as i32;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the shell never printed its pid; output so far: {output:?}");
    }

    /// The first ASCII number written immediately after `marker` anywhere in `text`.
    #[cfg(target_os = "linux")]
    fn first_number_after(text: &str, marker: &str) -> Option<u32> {
        let mut rest = text;
        while let Some(index) = rest.find(marker) {
            let after = &rest[index + marker.len()..];
            let digits: String = after
                .chars()
                .take_while(|character| character.is_ascii_digit())
                .collect();
            if !digits.is_empty() {
                return digits.parse().ok();
            }
            rest = after;
        }
        None
    }

    #[test]
    fn the_pty_registry_writes_its_state_rows_under_the_audits_lock() {
        let dir = TempDir::new("mcp-pty-lock");
        let install = dir.join("install");
        let data = dir.join("data");
        let files_root = dir.join("workspace");
        for path in [&install, &data, &files_root] {
            fs::create_dir_all(path).expect("the fixture directory is creatable");
        }
        let config = Config {
            install,
            data,
            port: 0,
            token_file: dir.join("token"),
            files_root,
            files_shared_root: None,
            release_version: None,
            release_sha: None,
            release_channel: None,
            supervised: false,
            console_url: None,
            console_token_file: None,
            console_allow_plaintext: false,
            mesh_broker: None,
            mesh_relay: None,
            mesh_stun: None,
            mesh_broker_pin: None,
            mesh_broker_pin_next: None,
            mesh_broker_allow_insecure: false,
            entry: crate::entry::EntryConfig::default(),
        };

        let server = super::DeviceServer::new(&config, terminal::Limits::default());

        assert!(
            server
                .terminal
                .shares_state_lock(&server.audit.write_lock()),
            "create/close must serialize state.sessions with the audit's lines"
        );
    }

    #[tokio::test]
    async fn an_unknown_tool_is_an_mcp_error() {
        let device = start("mcp-unknown-tool").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;

        let message = client
            .call("files.delete", json!({ "path": "notes/todo.txt" }))
            .await;

        assert!(
            message.get("result").is_none(),
            "an unknown tool has no result and no data: {message}"
        );
        assert_eq!(message["error"]["code"], -32602, "{message}");
        assert!(
            message["error"]["message"]
                .as_str()
                .is_some_and(|text| text.contains("files.delete")),
            "{message}"
        );
    }

    #[tokio::test]
    async fn a_call_appends_a_begin_line_before_its_end_line() {
        let device = start("mcp-audit-one").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;
        // Neither the handshake nor the listing is a tool call: the log records calls only.
        let _ = client.request("tools/list", json!({})).await;

        let message = client
            .call(
                "files.write",
                json!({ "path": "audit.txt", "content": "x" }),
            )
            .await;
        assert_eq!(message["result"]["isError"], false, "{message}");

        let lines = audit_lines(&device);
        // The harness begins a device-scope transaction through the tool surface, so the file
        // holds that pair too; the assertion is about the call this test made.
        let begin = audit_half(&lines, "files.write", "begin");
        assert_eq!(begin["decision"], "allow");
        assert!(
            begin["ok"].is_null(),
            "the authorization line carries no outcome yet: {begin:?}"
        );
        assert!(
            begin["ts_ms"].as_i64().is_some_and(|ts| ts > 0),
            "the line carries the device's clock: {begin:?}"
        );

        let end = audit_half(&lines, "files.write", "end");
        assert_eq!(end["event"], "end");
        assert_eq!(end["ok"], true);
        assert!(
            end.get("error_kind").is_none(),
            "a successful call has no error kind: {end:?}"
        );
        assert_eq!(begin["id"], end["id"], "the two lines name one call");
        assert!(
            end["ts_ms"].as_i64() >= begin["ts_ms"].as_i64(),
            "the end cannot precede the begin: {lines:?}"
        );
    }

    /// The `call` join key is additive: `begin` keeps writing the exact legacy line and
    /// `begin_traced` differs by that one optional field and nothing else.
    #[tokio::test]
    async fn a_begin_call_key_is_additive_and_backward_compatible() {
        let dir = TempDir::new("mcp-begin-call-key");
        let audit = super::Audit::new(&dir.join("data"));
        assert!(
            audit
                .begin(
                    1,
                    100,
                    "state.get",
                    "allow",
                    super::Arrival::Loopback,
                    None,
                    None,
                    None,
                    None,
                    false
                )
                .await
        );
        assert!(
            audit
                .begin_traced(
                    2,
                    200,
                    "state.get",
                    "allow",
                    super::Arrival::Loopback,
                    None,
                    None,
                    None,
                    None,
                    Some("call-2"),
                    false,
                )
                .await
        );
        let raw = fs::read_to_string(dir.join("data").join("events.jsonl"))
            .expect("both begin lines are on disk");
        let lines: Vec<Value> = raw
            .lines()
            .map(|line| serde_json::from_str(line).expect("an audit line is JSON"))
            .collect();
        assert_eq!(lines.len(), 2);
        let legacy = &lines[0];
        assert!(
            legacy.get("call").is_none(),
            "legacy line has no new key: {legacy}"
        );
        let traced = &lines[1];
        assert_eq!(traced["call"], json!("call-2"));
        let mut without_call = traced.clone();
        without_call
            .as_object_mut()
            .expect("a line is an object")
            .remove("call");
        let mut expected = legacy.clone();
        expected["id"] = json!(2);
        expected["ts_ms"] = json!(200);
        assert_eq!(
            without_call, expected,
            "the traced line differs only by `call`"
        );
    }

    /// The MCP dispatch stamps the same per-call key the journal pair carries onto its begin line.
    #[tokio::test]
    async fn a_dispatch_begin_carries_its_call_key() {
        let device = start("mcp-audit-call-key").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;

        let message = client.call("state.get", json!({})).await;
        assert!(message.get("error").is_none(), "{message}");
        let lines = audit_lines(&device);
        let begin = audit_half(&lines, "state.get", "begin");
        let call = begin["call"]
            .as_str()
            .expect("the dispatch wrote a call key");
        assert!(!call.is_empty(), "the join key is never blank: {begin:?}");
    }

    #[tokio::test]
    async fn every_audit_line_names_the_transport_the_call_arrived_on() {
        let device = start("mcp-audit-transport").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;

        let message = client.call("state.get", json!({})).await;
        assert!(message.get("error").is_none(), "{message}");

        let lines = audit_lines(&device);
        assert_eq!(lines.len(), 2, "one call is a begin and an end: {lines:?}");
        for line in &lines {
            assert_eq!(
                line["transport"], "loopback",
                "a line that does not say how the call arrived cannot be read back: {lines:?}"
            );
            assert!(
                line.get("peer").is_none(),
                "the loopback owner is not a mesh peer: {lines:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_denied_call_is_audited_with_ok_false_and_no_detail() {
        let device = start("mcp-audit-denied").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;

        // The pre-release `terminal.pty.*` names are deliberately not aliases: calling one is an
        // unknown tool, and that refusal is what this audit test records.
        let message = client.call("terminal.pty.create", json!({})).await;
        assert!(message.get("error").is_some(), "{message}");

        let lines = audit_lines(&device);
        assert_eq!(
            lines.len(),
            2,
            "a refused call is still a begin and an end: {lines:?}"
        );
        assert_eq!(lines[0]["event"], "begin");
        assert_eq!(lines[0]["tool"], "terminal.pty.create");
        assert_eq!(lines[0]["decision"], "deny");
        assert_eq!(lines[0]["ok"], Value::Null);
        assert_eq!(lines[1]["event"], "end");
        assert_eq!(lines[1]["ok"], false);
        assert_eq!(
            lines[1]["error_kind"], "unknown_tool",
            "the reason is a closed kind, not a message: {lines:?}"
        );
        assert!(
            lines[1].get("detail").is_none(),
            "the audit does not carry a message or an argument: {lines:?}"
        );
    }

    #[tokio::test]
    async fn a_refused_call_is_audited_as_refused() {
        let device = start("mcp-read-cap").await;
        let path = device.config.files_root.join("huge.bin");
        fs::File::create(&path)
            .expect("the sparse fixture is creatable")
            .set_len((MAX_FILE_BYTES + 1) as u64)
            .expect("the sparse length is settable");
        let mut client = Client::authorized(&device);
        client.initialize().await;

        let message = client
            .call("files.read", json!({ "path": "huge.bin" }))
            .await;

        assert!(message.get("error").is_none(), "the tool ran: {message}");
        assert_eq!(message["result"]["isError"], true, "{message}");
        assert!(
            text_of(&message).contains("cap"),
            "the refusal names the cap: {message}"
        );

        let lines = audit_lines(&device);
        // The harness's own `txn.begin` pair is in the file; the failed read is this test's call.
        let begin = audit_half(&lines, "files.read", "begin");
        assert_eq!(begin["decision"], "allow");
        let end = audit_half(&lines, "files.read", "end");
        assert_eq!(end["ok"], false, "a refused read is a failed call");
        assert_eq!(end["error_kind"], "refused");
    }

    #[tokio::test]
    async fn the_audit_never_records_an_argument_value() {
        let device = start("mcp-audit-no-echo").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;

        // The review's probe: a wrongly-typed value used to appear in serde's error message, which
        // the old audit stored as `detail`. The value is a sentinel, not a secret.
        let message = client
            .call(
                "memory.search",
                json!({ "query": "x", "limit": "SENTINELVALUE" }),
            )
            .await;
        assert_eq!(message["error"]["code"], -32602, "{message}");
        assert!(
            !message.to_string().contains("SENTINELVALUE"),
            "the response names the schema failure, not the value: {message}"
        );

        let raw = fs::read_to_string(device.config.data.join("events.jsonl"))
            .expect("the audit file is readable");
        assert!(
            !raw.contains("SENTINELVALUE"),
            "the audit line records the error kind, not the argument: {raw}"
        );
        let lines = audit_lines(&device);
        let end = audit_half(&lines, "memory.search", "end");
        assert_eq!(end["ok"], false);
        assert_eq!(end["error_kind"], "arguments");
    }

    #[test]
    fn a_command_summary_replaces_credentials_and_keeps_the_command() {
        let args = serde_json::json!({
            "command": "curl -H 'Authorization: Bearer srm_abc123456789' https://example.invalid password=hunter2"
        });
        let summary = super::summarize_args("runs.exec", args.as_object().expect("object"))
            .expect("a command is summarized");
        assert!(summary.contains("command="), "{summary}");
        assert!(
            summary.contains("***"),
            "credential shapes are replaced: {summary}"
        );
        assert!(
            !summary.contains("srm_abc123456789"),
            "the token is gone: {summary}"
        );
        assert!(
            !summary.contains("hunter2"),
            "the password is gone: {summary}"
        );
        assert!(
            super::summarize_args("memory.save", args.as_object().expect("object")).is_none(),
            "only runs.exec and the terminal tools get their arguments into the audit"
        );
        let terminal = serde_json::json!({ "session_id": "session-3", "data": "echo hi\r" });
        assert_eq!(
            super::summarize_args("terminal.write", terminal.as_object().expect("object")),
            Some("session=session-3".to_owned())
        );
        // A goal is a claim, not an operation an operator needs replayed: the audit names the
        // session and the action, and never the sentence a client wrote about itself. The action is
        // what tells Task 4's goal divider whether the claim was set or cleared.
        for (action, expected) in [
            ("set", "session=session-3 action=set"),
            ("clear", "session=session-3 action=clear"),
        ] {
            let goal = serde_json::json!({
                "id": "session-3",
                "action": action,
                "goal": "read the operator's private notes"
            });
            assert_eq!(
                super::summarize_args("terminal.goal", goal.as_object().expect("object")),
                Some(expected.to_owned()),
                "the summary names the session and the action, never the goal text"
            );
        }
        let clear = serde_json::json!({ "id": "session-3", "action": "clear" });
        assert_eq!(
            super::summarize_args("terminal.goal", clear.as_object().expect("object")),
            Some("session=session-3 action=clear".to_owned())
        );
    }

    #[test]
    fn browser_url_summary_scrubs_credentials_query_and_fragment() {
        for tool in ["browser.open", "browser.navigate"] {
            let args = serde_json::json!({
                "url": "https://alice:password-secret@example.test/private/path?token=query-secret#fragment-secret"
            });
            let summary = super::summarize_args(tool, args.as_object().expect("object"))
                .expect("a valid Browser URL is summarized");

            assert_eq!(summary, "url=https://example.test/private/path");
            for secret in [
                "alice",
                "password-secret",
                "query-secret",
                "fragment-secret",
            ] {
                assert!(!summary.contains(secret), "credential leaked: {summary}");
            }
        }
    }

    #[test]
    fn browser_url_summary_caps_and_rejects_invalid_urls() {
        let long = serde_json::json!({
            "url": format!("https://example.test/{}", "a".repeat(300))
        });
        let summary = super::summarize_args("browser.open", long.as_object().expect("object"))
            .expect("a long valid URL is summarized");
        assert!(
            summary.starts_with("url=https://example.test/"),
            "{summary}"
        );
        assert!(summary.chars().count() <= 200, "{summary}");

        for url in [
            "not a URL token=secret",
            "data:text/html,<title>secret</title>",
        ] {
            let args = serde_json::json!({ "url": url });
            assert_eq!(
                super::summarize_args("browser.navigate", args.as_object().expect("object")),
                None,
                "an invalid or hostless URL is never echoed raw: {url}"
            );
        }
    }

    /// A write's path is the operation fact ("what changed") the panel's diff control needs; the
    /// bytes and the optional root are payload and must never enter the audit.
    #[test]
    fn files_write_summary_carries_the_relative_path() {
        let args = serde_json::json!({
            "path": "src/app.rs",
            "content": "a secret payload that is never an audit fact",
            "encoding": "utf8",
            "root": "C:\\Users\\alice\\workspace",
        });
        let summary = super::summarize_args("files.write", args.as_object().expect("object"))
            .expect("a write's relative path is summarized");
        assert_eq!(summary, "path=src/app.rs");
        for payload in ["secret payload", "utf8", "alice", "workspace"] {
            assert!(
                !summary.contains(payload),
                "only the path is kept: {summary}"
            );
        }
    }

    #[test]
    fn a_host_path_or_absolute_path_is_not_echoed() {
        let oversized = format!("{}.rs", "a".repeat(4_096));
        for raw in [
            "../../etc/passwd",
            "src/../../etc/passwd",
            "/home/x/y",
            "C:\\Users\\alice\\secret.txt",
            "\\\\server\\share\\secret.txt",
            "src/app\n.rs",
            "src\0app.rs",
            "src\tapp.rs",
            "src app.rs",
            oversized.as_str(),
        ] {
            let args = serde_json::json!({ "path": raw, "content": "payload" });
            let summary = super::summarize_args("files.write", args.as_object().expect("object"));
            assert_eq!(
                summary, None,
                "traversal, host paths, control bytes and oversized names are refused: {raw:?}"
            );
        }
        // A missing or wrongly typed path is not a fact either; nor does the summary invent one.
        for args in [
            serde_json::json!({ "content": "payload" }),
            serde_json::json!({ "path": 7, "content": "payload" }),
        ] {
            assert_eq!(
                super::summarize_args("files.write", args.as_object().expect("object")),
                None
            );
        }
        // `.` is normalized away, matching the Files API's echo and the panel's parser.
        let args = serde_json::json!({ "path": "./src/app.rs" });
        assert_eq!(
            super::summarize_args("files.write", args.as_object().expect("object")),
            Some("path=src/app.rs".to_owned())
        );
    }

    #[test]
    fn other_file_tools_keep_their_arguments_out_of_the_audit() {
        let args = serde_json::json!({ "path": "src/app.rs", "content": "payload" });
        for tool in ["files.read", "files.list", "files.mkdir"] {
            assert_eq!(
                super::summarize_args(tool, args.as_object().expect("object")),
                None,
                "{tool} is not a write and keeps its arguments out of the audit"
            );
        }
    }

    #[tokio::test]
    async fn reaper_audits_idle_abort_with_panel_owner() {
        let dir = TempDir::new("txn-reaper-audit");
        let audit = Arc::new(super::Audit::new(&dir.join("data")));
        let txns = Arc::new(crate::txns::TxnRegistry::new("reaper"));
        let txn = txns
            .begin(
                Holder::install(),
                "abandoned work",
                Some(SessionRef::new("session-1")),
                None,
                1,
            )
            .expect("the transaction begins");

        let browser = browser::BrowserRegistry::new(&dir.join("data"), &dir.join("install"));
        super::reap_idle(&txns, &audit, &browser, 86_400_001).await;

        assert_eq!(
            txns.get(txn.id()).map(|record| record.state()),
            Some(TxnState::Aborted),
            "cleanup happens before the best-effort audit"
        );
        let raw = fs::read_to_string(dir.join("data").join("events.jsonl"))
            .expect("the owner abort audit is on disk");
        let rows: Vec<Value> = raw
            .lines()
            .map(|line| serde_json::from_str(line).expect("each audit row is JSON"))
            .collect();
        assert_eq!(
            rows.len(),
            2,
            "one owner abort has exactly two audit rows: {rows:?}"
        );
        let begin = rows
            .iter()
            .find(|row| row["event"] == "begin" && row["tool"] == "txn.abort")
            .expect("the owner abort has a begin row");
        assert_eq!(begin["decision"], "allow");
        assert_eq!(begin["transport"], "panel");
        assert_eq!(begin["txn"], txn.id().as_str());
        assert_eq!(
            begin["args"],
            "reason=the transaction was idle for 24 hours"
        );
        assert_eq!(begin["ts_ms"], 86_400_001);
        let end = rows
            .iter()
            .find(|row| row["event"] == "end" && row["id"] == begin["id"])
            .expect("the owner abort's end row pairs by id");
        assert_eq!(end["ok"], true);
        assert_eq!(end["outcome"], "aborted");
        assert_eq!(end["transport"], "panel");
        assert_eq!(end["txn"], txn.id().as_str());
        assert_eq!(end["ts_ms"], 86_400_001);
    }

    #[tokio::test]
    async fn reaper_audit_failure_does_not_prevent_idle_cleanup() {
        let dir = TempDir::new("txn-reaper-audit-blocked");
        fs::write(dir.join("blocked"), b"a file, not a directory")
            .expect("the audit path is blocked");
        let audit = Arc::new(super::Audit::new(&dir.join("blocked")));
        let txns = Arc::new(crate::txns::TxnRegistry::new("reaper"));
        let txn = txns
            .begin(
                Holder::install(),
                "abandoned work",
                Some(SessionRef::new("session-1")),
                None,
                1,
            )
            .expect("the transaction begins");

        let browser = browser::BrowserRegistry::new(&dir.join("data"), &dir.join("install"));
        super::reap_idle(&txns, &audit, &browser, 86_400_001).await;

        let ended = txns.get(txn.id()).expect("the record is retained");
        assert_eq!(ended.state(), TxnState::Aborted);
        assert_eq!(
            ended.reason(),
            Some("the transaction was idle for 24 hours")
        );
        assert_eq!(
            txns.working_count(),
            0,
            "the slot is freed despite audit failure"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_runs_command_is_audited_with_its_outcome() {
        let device = start("mcp-audit-command").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;

        let message = client
            .call("runs.exec", json!({ "command": "echo", "args": ["hello"] }))
            .await;
        assert!(message.get("result").is_some(), "{message}");

        let lines = audit_lines(&device);
        let begin = audit_half(&lines, "runs.exec", "begin");
        let args = begin["args"].as_str().expect("the command is summarized");
        assert_eq!(
            args, "command=echo",
            "the command an operator can read: {args}"
        );

        let end = audit_half(&lines, "runs.exec", "end");
        assert_eq!(end["outcome"], "exit 0", "the end names its outcome: {end}");
    }

    #[tokio::test]
    async fn a_begin_line_survives_a_call_that_never_wrote_its_end() {
        let dir = TempDir::new("audit-begin-only");
        let audit = super::Audit::new(&dir.join("data"));

        audit
            .begin(
                7,
                123,
                "files.write",
                "allow",
                super::Arrival::Loopback,
                None,
                None,
                None,
                None,
                false,
            )
            .await;

        // This is the crash/session-close window: the side effect may have happened, and the only
        // surviving line is the authorization line. It must be there, on its own.
        let raw = fs::read_to_string(dir.join("data").join("events.jsonl"))
            .expect("the begin line is on disk");
        let line: Value = serde_json::from_str(raw.trim()).expect("the line is JSON");
        assert_eq!(line["id"], 7);
        assert_eq!(line["event"], "begin");
        assert_eq!(line["tool"], "files.write");
        assert_eq!(line["decision"], "allow");
        // A call with no transaction does not carry the key at all: the audit omits the field when
        // there is nothing to group under, and `line["txn"]` reads as null either way.
        assert!(
            line.as_object()
                .is_some_and(|line| !line.contains_key("txn")),
            "a call with no transaction carries no txn field: {line}"
        );
        assert!(
            line["txn"].is_null(),
            "no transaction fired this call: {line}"
        );
    }

    #[tokio::test]
    async fn an_unwritable_audit_returns_false_for_begin() {
        let dir = TempDir::new("audit-unwritable");
        fs::write(dir.join("blocked"), b"a file, not a directory").expect("the blocking file");
        let audit = super::Audit::new(&dir.join("blocked"));

        assert!(
            !audit
            .begin(
                1,
                1,
                "files.write",
                "allow",
                super::Arrival::Loopback,
                None,
                None,
                None,
                None,
                false,
            )
            .await,
            "the caller must be able to refuse the call when its authorization line cannot be written"
        );
    }

    #[tokio::test]
    async fn the_audit_rotates_once_at_its_cap_and_replaces_the_previous_generation() {
        let dir = TempDir::new("audit-rotation");
        let audit = super::Audit::with_cap(dir.join("events.jsonl"), 400);

        for id in 1..=40 {
            audit
                .begin(
                    id,
                    id as i64,
                    "files.read",
                    "allow",
                    super::Arrival::Loopback,
                    None,
                    None,
                    None,
                    None,
                    false,
                )
                .await;
            audit
                .end(
                    id,
                    id as i64,
                    true,
                    None,
                    super::Arrival::Loopback,
                    None,
                    None,
                    None,
                    None,
                    None,
                )
                .await;
        }

        let current =
            fs::read_to_string(dir.join("events.jsonl")).expect("the current audit file exists");
        let rotated =
            fs::read_to_string(dir.join("events.1.jsonl")).expect("the rotated audit file exists");

        assert!(
            current.contains("\"id\":40"),
            "the newest line stays in the current file"
        );
        assert!(
            !rotated.contains("\"id\":1"),
            "the first generation was replaced by a later rotation, not accumulated: {rotated}"
        );
        assert!(
            current.lines().count() < 40 && rotated.lines().count() < 40,
            "neither file holds the whole history: {current:?} / {rotated:?}"
        );
        for line in current.lines().chain(rotated.lines()) {
            serde_json::from_str::<Value>(line).expect("every audit line is JSON");
        }
    }

    #[tokio::test]
    async fn a_body_over_the_limit_is_refused_before_any_parse() {
        let device = start("mcp-body-limit").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;

        // The marker is the side effect the refused call would have made.
        let marker = device.config.files_root.join("too-big.txt");
        let refused = client
            .try_post(json!({
                "jsonrpc": "2.0",
                "id": 99,
                "method": "tools/call",
                "params": {
                    "name": "files.write",
                    "arguments": {
                        "path": "too-big.txt",
                        "content": "x".repeat(MAX_BODY_BYTES + 1),
                    }
                }
            }))
            .await;

        match refused {
            Ok(response) => assert_eq!(
                response.status(),
                StatusCode::PAYLOAD_TOO_LARGE,
                "an oversized body is refused as 413"
            ),
            Err(error) => {
                // Windows reports the same refusal as a transport abort: the server answers and
                // closes while the client is still writing the 9 MiB request. The Linux contract
                // stays pinned to the 413 response.
                #[cfg(windows)]
                assert!(
                    error.is_request() || error.is_connect() || error.is_body(),
                    "the abort is the refusal's transport report, not a timeout or a builder error: {error}"
                );
                #[cfg(not(windows))]
                panic!("the MCP server answers 413 on Linux: {error}");
            }
        }

        assert!(
            !marker.exists(),
            "the capability never ran: {} must not exist",
            marker.display()
        );
        assert!(
            audit_lines(&device).is_empty(),
            "not even a begin line exists: rmcp never parsed the request"
        );
    }

    #[tokio::test]
    async fn an_oversized_content_length_is_refused_without_reading_the_body() {
        let device = start("mcp-content-length").await;
        // Ten gigabytes declared, zero bytes sent: the refusal must come from the header alone.
        let declared = 10_u64 * 1024 * 1024 * 1024;
        let app = crate::http::router(
            &device.config,
            Store::new(
                &device.config.install,
                &device.config.data,
                device.config.release(),
            ),
        );
        let request = Request::builder()
            .method("POST")
            .uri("/mcp")
            .header(header::CONTENT_TYPE, "application/json")
            .header(AUTHORIZATION, format!("Bearer {}", token_hex()))
            .header(header::CONTENT_LENGTH, declared.to_string())
            .body(Body::empty())
            .expect("the request builds");

        let response = app.oneshot(request).await.expect("the router answers");

        assert_eq!(
            response.status(),
            StatusCode::PAYLOAD_TOO_LARGE,
            "a declared body over the cap is refused from the header"
        );
        assert!(audit_lines(&device).is_empty());
    }

    #[test]
    fn every_registry_tool_has_an_implementation_and_every_implementation_is_registered() {
        let mut registry: Vec<&str> = CAPABILITIES
            .iter()
            .flat_map(|capability| capability.tools)
            .map(|tool| tool.name)
            .collect();
        for name in &registry {
            assert!(
                crate::capabilities::owns(name),
                "{name} is advertised but no capability module declares it"
            );
        }

        let mut implementations: Vec<&str> = crate::capabilities::names().collect();
        implementations.sort_unstable();
        registry.sort_unstable();
        assert_eq!(
            implementations, registry,
            "the registry and the capability modules must name the same tools"
        );
    }

    /// **A MIGRATED TOOL OWNS ITS SCHEMA AND ITS GUIDE (rounds 15–16).** The declaration is the
    /// one place; the legacy schema match and the legacy dispatch table must not still carry it.
    #[test]
    fn every_migrated_tool_has_a_declared_schema_and_a_guide() {
        let declared: Vec<_> = summrise_core::capabilities::DECLARED.to_vec();
        assert!(!declared.is_empty(), "at least one capability has migrated");
        for capability in declared {
            assert!(
                !capability.guide.is_empty(),
                "{}: a migrated capability has a guide",
                capability.name
            );
            for tool in capability.tools {
                assert!(
                    tool.schema.is_some(),
                    "{}: a migrated capability declares its schema beside its tools",
                    tool.name
                );
                assert!(
                    crate::capabilities::owns(tool.name),
                    "{}: the capability module runs every declared tool",
                    tool.name
                );
                assert!(
                    summrise_core::registry::tool(tool.name).is_some(),
                    "{}: the declaration is in the registry",
                    tool.name
                );
            }
        }
        // The migrated set and the capability router agree, tool for tool.
        let mut router: Vec<&str> = crate::capabilities::names().collect();
        let mut declared_names: Vec<&str> = summrise_core::capabilities::DECLARED
            .iter()
            .flat_map(|capability| capability.tools)
            .map(|tool| tool.name)
            .collect();
        router.sort_unstable();
        declared_names.sort_unstable();
        assert_eq!(
            router, declared_names,
            "the router runs every declared tool"
        );
    }

    /// The guide is generated from the declarations; every migrated tool appears once, and no tool
    /// outside them appears as its own heading.
    #[test]
    fn the_guide_names_each_migrated_tool_once() {
        let guide = summrise_core::registry::guide();
        let mut headings = 0;
        for capability in summrise_core::capabilities::DECLARED {
            for tool in capability.tools {
                let heading = format!("## {}", tool.name);
                assert_eq!(
                    guide.matches(&heading).count(),
                    1,
                    "{}: one heading per tool",
                    tool.name
                );
                headings += 1;
            }
        }
        assert_eq!(
            guide.matches("## ").count(),
            headings,
            "the guide has no heading for a tool the declarations do not own"
        );
        assert!(guide.starts_with("# files"), "the capability heading leads");
    }

    /// The advertised schema is the declaration's, not a copy: a change in the module changes the
    /// wire without touching the surface.
    #[test]
    fn every_migrated_schema_comes_from_its_declaration() {
        for capability in summrise_core::capabilities::DECLARED {
            for declared in capability.tools {
                let schema = with_working_txn_arg(
                    declared.name,
                    (declared
                        .schema
                        .expect("a migrated tool declares its schema"))(),
                );
                let advertised =
                    summrise_core::registry::tool(declared.name).expect("in the registry");
                assert_eq!(
                    input_schema(advertised),
                    schema,
                    "{}: the advertised schema is the declared one plus the surface's txn override",
                    declared.name
                );
            }
        }
    }

    /// **EVERY REQUIRED TOOL TELLS A CLIENT IT MAY NAME ITS TRANSACTION.** The gate accepts a `txn`
    /// argument and strips it before the capability's parser; a schema that says
    /// `additionalProperties: false` and never lists `txn` hides the override from a client that
    /// validates its own arguments. The property is optional (inheritance needs no argument) and
    /// absent from every exempt tool.
    #[test]
    fn every_required_tool_advertises_the_transaction_override() {
        for capability in summrise_core::registry::CAPABILITIES {
            for declared in capability.tools {
                let schema = input_schema(declared);
                let property = schema["properties"].get(WORKING_TXN_ARG);
                let policy = summrise_core::registry::txn_policy(declared.name)
                    .unwrap_or(summrise_core::TxnPolicy::Required);
                if policy == summrise_core::TxnPolicy::Required {
                    assert_eq!(
                        property.and_then(|property| property["type"].as_str()),
                        Some("string"),
                        "{}: a Required tool advertises its txn override",
                        declared.name
                    );
                    assert!(
                        !schema["required"]
                            .as_array()
                            .is_some_and(|required| required
                                .iter()
                                .any(|name| name == WORKING_TXN_ARG)),
                        "{}: the override is optional, because inheritance needs no argument",
                        declared.name
                    );
                } else if let Some(property) = property {
                    // `txn.commit`/`txn.abort` have a `txn` argument of their own: the record they
                    // end, required on the wire. It is not the gate's override, which an exempt
                    // call never rides.
                    assert!(
                        schema["required"]
                            .as_array()
                            .is_some_and(|required| required
                                .iter()
                                .any(|name| name == WORKING_TXN_ARG)),
                        "{}: an exempt tool's txn property is its own required argument",
                        declared.name
                    );
                    assert_eq!(
                        property["type"], "string",
                        "{}: its own txn is a string id",
                        declared.name
                    );
                }
            }
        }
    }

    /// A name a capability does not declare is not its call to answer: the router leaves it to the
    /// plugin path, so a plugin may still own that name.
    #[test]
    fn an_unknown_tool_falls_through_the_capability_router() {
        assert!(crate::capabilities::owns("files.read"));
        assert!(crate::capabilities::owns("memory.append"));
        assert!(!crate::capabilities::owns("files.nope"));
        assert!(!crate::capabilities::owns("memory.nope"));
        assert!(!crate::capabilities::owns("memory"));
    }

    /// **EVERY ADVERTISED SCHEMA IS A REAL OBJECT SCHEMA, AND NO TOOL FALLS INTO THE FALLBACK.**
    ///
    /// `input_schema` ends with `_ => json!({ "type": "object" })`, which is what a tool with no arm
    /// would silently advertise: a schema that accepts anything, tells a client nothing, and refuses
    /// nothing. **Nothing asserted that every registry tool had an arm** — the alignment test above
    /// checks the dispatch rows, not the schema table, and those were two different lists.
    ///
    /// It also validates each schema the way a client would: an object, a `properties` map, every
    /// `required` name actually a property, and `additionalProperties` set (the device's `parse`
    /// refuses unknown keys, so a schema that omitted the flag would describe a call the device then
    /// rejects — the client cannot know its own mistake from the schema alone).
    ///
    /// MUTATION (run, not asserted): deleting `forward.list`'s arm made it advertise `{"type":
    /// "object"}` and this fail with `forward.list: the device refuses an unknown key, so the schema
    /// must say so: {"type":"object"}`. Restored, green.
    #[test]
    fn every_advertised_schema_is_a_real_object_schema() {
        let mut fallbacks = Vec::new();
        for capability in CAPABILITIES {
            for definition in capability.tools {
                let schema = input_schema(definition);
                let object = schema.as_object().unwrap_or_else(|| {
                    panic!("{}: the schema is an object: {schema}", definition.name)
                });
                assert_eq!(
                    object.get("type").and_then(Value::as_str),
                    Some("object"),
                    "{}: the schema type is object: {schema}",
                    definition.name
                );
                let properties = object
                    .get("properties")
                    .and_then(Value::as_object)
                    .map(|properties| properties.keys().cloned().collect::<Vec<_>>())
                    .unwrap_or_default();
                // THE FALLBACK IS RECOGNISABLE, AND IT IS NOT "NO ARGUMENTS": eleven tools really
                // take none, and each says so with `"properties": {}` and
                // `"additionalProperties": false`. The fallback is the bare `{"type": "object"}`.
                if !object.contains_key("additionalProperties") {
                    fallbacks.push(definition.name);
                }
                if let Some(required) = object.get("required").and_then(Value::as_array) {
                    for name in required {
                        let name = name.as_str().unwrap_or_default();
                        assert!(
                            properties.iter().any(|property| property == name),
                            "{}: `required` names {name}, which is not a property of the schema: {schema}",
                            definition.name
                        );
                    }
                }
                assert!(
                    object.contains_key("additionalProperties"),
                    "{}: the device refuses an unknown key, so the schema must say so: {schema}",
                    definition.name
                );
            }
        }
        assert!(
            fallbacks.is_empty(),
            "these tools advertise the fallback schema instead of their own: {fallbacks:?}"
        );
    }

    /// **THE PAGE THAT DRAWS A RULE'S STATE MUST KNOW EVERY FIELD THE DEVICE PUTS IN IT.**
    ///
    /// `forward.list` is a hand-built `json!` in the dispatch below, and the console's
    /// `ForwardRules.tsx` renders the nine fields it knows out of it. Neither side can see the
    /// other's list: a field ADDED to the `json!` reaches no surface and a field REMOVED from it
    /// reaches a page that shows a blank, and both are green on every test this repository runs —
    /// the device's tests use `ForwardState`'s own serialization, which is the SOURCE the `json!`
    /// duplicates, and the page's tests use a fixture copied from the `json!`.
    ///
    /// **THE SOURCE IS READ, NOT THE PAGE'S TYPESCRIPT PARSED.** `forwardApi.ts`'s `ForwardRow` is a
    /// type; its members are what the page draws. The check is that the `json!` and this
    /// `ForwardState` agree key for key, and that every one of those keys appears in the page's own
    /// type — so a field the device serves and the page ignores is a deliberate decision that has
    /// to be written in this test, not an accident nobody sees.
    #[test]
    fn the_forward_list_serves_every_field_the_row_state_has() {
        // The `json!` in the dispatch, read back through serde so the comparison is between two
        // serialized objects rather than between a literal and a list somebody typed.
        let served: ForwardState = ForwardState {
            name: "shape".to_owned(),
            listen: "127.0.0.1:1".to_owned(),
            target: "127.0.0.1:2".to_owned(),
            via: "u@127.0.0.1:22".to_owned(),
            listening: true,
            since_ms: Some(1),
            last_error: Some("x".to_owned()),
            attempts: 1,
            connections: 1,
        };
        let source = serde_json::to_value(&served).expect("ForwardState serializes");
        let source_keys: Vec<String> = source
            .as_object()
            .map(|object| object.keys().cloned().collect())
            .unwrap_or_default();
        assert!(
            !source_keys.is_empty(),
            "ForwardState serialized to something that is not an object: {source}"
        );

        // THE DISPATCH'S OWN ANSWER, taken from the running handler rather than from a copy: the
        // registry's list is built by the same `json!`, so a test that restated it would be the
        // second copy this test exists to stop.
        let served_keys = forward_list_keys();
        let mut missing = Vec::new();
        for key in &source_keys {
            if !served_keys.iter().any(|served| served == key) {
                missing.push(key.clone());
            }
        }
        let mut invented = Vec::new();
        for key in &served_keys {
            if !source_keys.iter().any(|source| source == key) {
                invented.push(key.clone());
            }
        }
        assert!(
            missing.is_empty(),
            "ForwardState carries {missing:?}, and `forward.list` does not serve it — a field \
             this row's state has and the wire does not"
        );
        assert!(
            invented.is_empty(),
            "`forward.list` serves {invented:?}, which is not a field of ForwardState — a key with \
             no state behind it"
        );

        // AND THE PAGE DRAWS ALL OF THEM. `forwardApi.ts` is read as text because its `ForwardRow`
        // is a type, and its members are the surface's contract with this answer.
        let page = include_str!("../../console/web/src/forwardApi.ts");
        let absent: Vec<&String> = source_keys
            .iter()
            .filter(|key| {
                !page.contains(&format!("\n  {key}:")) && !page.contains(&format!("\n  {key}?:"))
            })
            .collect();
        assert!(
            absent.is_empty(),
            "forward.list serves {absent:?}, and console/web/src/forwardApi.ts's ForwardRow has no \
             member for it — the device sends a fact the page cannot draw"
        );
    }

    /// **A DESCRIPTION THAT STATES A NUMBER IS A PROMISE, AND NOTHING TIED THE NUMBERS TO THE CODE.**
    ///
    /// The registry's `description` is the MCP tool description: it is what a client's model reads
    /// before it calls. Several of them state limits — "at most 1000 entries", "at most 16 sessions",
    /// "a frame over 8 MiB is refused" — and a limit that drifts from the constant behind it makes
    /// the description a lie in the one direction that matters: the model budgets for a number the
    /// device does not honour.
    ///
    /// The check is a table of (tool, the text the description must contain, the constant, the text
    /// its value must render as). **It reads the CONSTANTS, not a copy of them**, so changing
    /// `MAX_SESSIONS` to 32 without touching the sentence fails here instead of in a model's context
    /// window.
    ///
    /// MUTATION (run, not asserted): setting `MAX_SESSIONS` to 32 while the sentence still said 16
    /// made this fail with `terminal.create: the description must state \`At most 32 sessions\` (the
    /// value is 32); it says \`… At most 16 sessions may be live …\``. Restored, green.
    #[test]
    fn the_limits_a_description_states_are_the_limits_the_code_enforces() {
        use crate::capabilities::browser;
        use crate::capabilities::files;
        use crate::capabilities::memory;
        use crate::capabilities::monitor;
        use crate::capabilities::runs;
        use crate::capabilities::terminal;
        use crate::plugins::logs;

        // (tool, text the description must contain, the value the constant renders as)
        let rows: [(&str, String, &str); 14] = [
            (
                "files.list",
                format!("{} entries", files::MAX_LIST_ENTRIES),
                &format!("{}", files::MAX_LIST_ENTRIES),
            ),
            (
                "memory.export",
                format!("up to {}", human_bytes(memory::MAX_EXPORT_BYTES)),
                &human_bytes(memory::MAX_EXPORT_BYTES),
            ),
            (
                "terminal.create",
                format!("At most {} sessions", terminal::MAX_SESSIONS),
                &format!("{}", terminal::MAX_SESSIONS),
            ),
            (
                "terminal.create",
                format!("retains {}", human_bytes(terminal::BUFFER_BYTES)),
                &human_bytes(terminal::BUFFER_BYTES),
            ),
            (
                "terminal.create",
                format!("idle for {} minutes", terminal::IDLE_TIMEOUT_MS / 60_000),
                &format!("{}", terminal::IDLE_TIMEOUT_MS / 60_000),
            ),
            (
                "terminal.write",
                format!("At most {}", human_bytes(terminal::MAX_INPUT_BYTES)),
                &human_bytes(terminal::MAX_INPUT_BYTES),
            ),
            (
                "terminal.write",
                format!(
                    "cannot finish in {} seconds",
                    terminal::WRITE_TIMEOUT_MS / 1_000
                ),
                &format!("{}", terminal::WRITE_TIMEOUT_MS / 1_000),
            ),
            (
                "terminal.read",
                format!("newest {}", human_bytes(terminal::BUFFER_BYTES)),
                &human_bytes(terminal::BUFFER_BYTES),
            ),
            (
                "terminal.resize",
                format!("1..={}", terminal::MAX_DIMENSION),
                &format!("{}", terminal::MAX_DIMENSION),
            ),
            (
                "browser.open",
                format!("at most {} tabs", browser::MAX_TABS),
                &format!("{}", browser::MAX_TABS),
            ),
            (
                "browser.eval",
                format!("over {} is refused", human_bytes(browser::EVAL_MAX_BYTES)),
                &human_bytes(browser::EVAL_MAX_BYTES),
            ),
            (
                "monitor.add",
                format!("At most {} targets", monitor::MAX_TARGETS),
                &format!("{}", monitor::MAX_TARGETS),
            ),
            (
                "monitor.add",
                format!("at least {} ms", monitor::MIN_INTERVAL_MS),
                &format!("{}", monitor::MIN_INTERVAL_MS),
            ),
            (
                "runs.exec",
                format!("at most {} variables", runs::MAX_ENV_VARS),
                &format!("{}", runs::MAX_ENV_VARS),
            ),
        ];
        let _ = logs::MAX_LOG_LINES;

        for (tool, needle, rendered) in rows {
            let definition =
                summrise_core::registry::tool(tool).unwrap_or_else(|| panic!("{tool} is declared"));
            assert!(
                definition.description.contains(&needle),
                "{tool}: the description must state `{needle}` (the value is {rendered}); it says \
                 `{}`",
                definition.description
            );
        }

        // THE ROWS THAT ARE PLAIN NUMBERS, kept separate because they need no unit conversion.
        let plain: [(&str, String, usize); 5] = [
            (
                "browser.screenshot",
                format!("{} MiB", browser::SCREENSHOT_MAX_BYTES / (1024 * 1024)),
                browser::SCREENSHOT_MAX_BYTES / (1024 * 1024),
            ),
            (
                "browser.cast",
                format!("{} MiB", browser::CAST_MAX_BYTES / (1024 * 1024)),
                browser::CAST_MAX_BYTES / (1024 * 1024),
            ),
            (
                "browser.cast",
                format!("{} s unpolled", browser::CAST_IDLE_MS / 1_000),
                (browser::CAST_IDLE_MS / 1_000) as usize,
            ),
            (
                "runs.list",
                format!("defaults to {}", runs::DEFAULT_LIST_LIMIT),
                runs::DEFAULT_LIST_LIMIT,
            ),
            (
                "plugins.logs",
                format!("at most {}", logs::MAX_LOG_LINES),
                logs::MAX_LOG_LINES,
            ),
        ];
        for (tool, needle, rendered) in plain {
            let definition =
                summrise_core::registry::tool(tool).unwrap_or_else(|| panic!("{tool} is declared"));
            assert!(
                definition.description.contains(&needle),
                "{tool}: the description must state `{needle}` (the value is {rendered}); it says \
                 `{}`",
                definition.description
            );
        }
    }

    /// The way a byte count is written in these descriptions: exact powers of two as whole MiB.
    fn human_bytes(bytes: usize) -> String {
        if bytes.is_multiple_of(1024 * 1024) {
            format!("{} MiB", bytes / (1024 * 1024))
        } else if bytes.is_multiple_of(1024) {
            format!("{} KiB", bytes / 1024)
        } else {
            format!("{bytes} bytes")
        }
    }

    /// **THE SCHEMA'S `required` AND THE PARSER'S REQUIRED FIELDS ARE THE SAME LIST, AND NOTHING SAID
    /// SO.**
    ///
    /// A tool's schema is what a client validates against; `parse::<Args>` is what the device enforces
    /// (`#[serde(deny_unknown_fields)]` plus every non-`Option` field). **The two are written twice**,
    /// by hand, in two files — the schema in the `input_schema` match, the fields in the argument
    /// struct — and a field that is required in one and optional in the other is a client's bug: it
    /// sends what the schema said, or omits what the schema did not require, and the device answers a
    /// refusal the client cannot explain.
    ///
    /// This checks the direction that matters at the wire: for every tool with a struct, the schema's
    /// TOP-LEVEL `required` names are exactly the struct's non-`Option` fields. Nested objects are
    /// checked by the same rule, one level down (see the recursion below), because `auth` is a
    /// required object whose `kind` is required inside it.
    ///
    /// **MUTATIONS, RUN AND RECORDED — AND ONE OF THE THREE DID NOT FIRE, WHICH IS THE HONEST LIMIT OF
    /// THIS TEST.**
    ///
    /// - A: adding a property to `forward.add`'s schema that no argument struct field parses -> fails
    ///   with `forward.add: the schema offers ["retries"], which this table does not classify`.
    /// - B: dropping `name` from the schema's `required` while the parser still needs it -> fails with
    ///   `forward.add: the parser requires ["name"] but the schema does not`.
    /// - C: adding `retries: u32` to `ForwardAddArgs` -> **STAYS GREEN.** The table above is written
    ///   by hand beside the struct, so a field added to the struct is invisible here; only a field
    ///   added to the SCHEMA is caught. The table catches the direction that breaks a client (the
    ///   schema promising what the device refuses, and the schema omitting what the device needs) and
    ///   misses the direction that breaks the module (a required field nobody told the schema about).
    ///   Closing that needs the argument structs to derive their schema instead of being described
    ///   by hand, which is a change this branch is not the place for.
    #[test]
    fn every_schemas_required_set_is_the_parsers_required_set() {
        // The pairs, written out because the mapping is a fact of this module and not of a name
        // convention: a handler parses ONE struct, and this test needs to know which.
        let pairs: [(&str, Required); 55] = [
            (
                "files.read",
                Required::new(&["path"], &["root", "encoding"]),
            ),
            (
                "files.write",
                Required::new(&["path", "content"], &["root", "encoding"]),
            ),
            ("files.mkdir", Required::new(&["path"], &["root"])),
            ("files.list", Required::new(&["path"], &["root"])),
            ("memory.append", Required::new(&["text"], &["tags"])),
            ("memory.update", Required::new(&["id", "text", "tags"], &[])),
            ("memory.delete", Required::new(&["id"], &[])),
            ("memory.search", Required::new(&["query"], &["limit"])),
            ("memory.list", Required::new(&[], &["limit", "tag"])),
            ("memory.export", Required::new(&[], &[])),
            (
                "terminal.create",
                Required::new(
                    &["kind"],
                    &[
                        "shell",
                        "host",
                        "port",
                        "user",
                        "auth",
                        "host_key",
                        "baud",
                        "parity",
                        "data_bits",
                        "stop_bits",
                        "rows",
                        "cols",
                        "goal",
                    ],
                ),
            ),
            ("terminal.write", Required::new(&["id", "data"], &[])),
            (
                "terminal.read",
                Required::new(&["id"], &["cursor", "wait_ms", "limit"]),
            ),
            (
                "terminal.resize",
                Required::new(&["id", "rows", "cols"], &[]),
            ),
            ("terminal.close", Required::new(&["id"], &[])),
            ("terminal.list", Required::new(&[], &[])),
            ("terminal.goal", Required::new(&["id", "action"], &["goal"])),
            ("terminal.screen", Required::new(&["id"], &["lines"])),
            ("browser.list", Required::new(&[], &[])),
            (
                "browser.open",
                Required::new(&["url"], &["width", "height"]),
            ),
            ("browser.navigate", Required::new(&["target", "url"], &[])),
            (
                "browser.eval",
                Required::new(&["target", "expression"], &[]),
            ),
            ("browser.screenshot", Required::new(&["target"], &[])),
            ("browser.cast", Required::new(&["target"], &[])),
            ("browser.close", Required::new(&["target"], &[])),
            ("browser.shutdown", Required::new(&[], &[])),
            (
                "forward.add",
                // `supervise` is an opt-in field in BOTH the schema (core/capabilities/forward.rs)
                // and the parser (ForwardAddArgs): absent keeps the legacy rule. The table must
                // classify it as optional, or every client that omits it fails this check.
                Required::new(
                    &["name", "listen", "target", "via", "auth"],
                    &["host_key", "supervise"],
                ),
            ),
            ("forward.remove", Required::new(&["name"], &[])),
            ("forward.list", Required::new(&[], &[])),
            (
                "monitor.add",
                Required::new(
                    &["kind", "host", "port", "interval_ms"],
                    &["path", "expect"],
                ),
            ),
            ("monitor.remove", Required::new(&["id"], &[])),
            ("monitor.list", Required::new(&[], &[])),
            ("monitor.probe", Required::new(&["id"], &[])),
            ("monitor.status", Required::new(&["id"], &[])),
            (
                "runs.exec",
                Required::new(
                    &["command"],
                    &[
                        "args",
                        "shell",
                        "cwd",
                        "timeout_ms",
                        "env",
                        "idempotency_key",
                        "wait",
                    ],
                ),
            ),
            ("runs.list", Required::new(&[], &["limit"])),
            ("runs.get", Required::new(&["id"], &[])),
            ("system.process_list", Required::new(&[], &["name"])),
            ("system.process_kill", Required::new(&[], &["pid", "name"])),
            (
                "system.net_test",
                Required::new(&["host", "port"], &["timeout_ms"]),
            ),
            ("host.facts", Required::new(&[], &[])),
            ("host.restart", Required::new(&[], &[])),
            ("screen.capture", Required::new(&[], &[])),
            ("state.get", Required::new(&[], &[])),
            ("journal.get", Required::new(&["traces"], &[])),
            ("journal.read", Required::new(&["limit"], &["before_seq"])),
            ("plugins.list", Required::new(&[], &[])),
            ("plugins.inspect", Required::new(&["path"], &[])),
            ("plugins.add", Required::new(&["path"], &[])),
            ("plugins.remove", Required::new(&["namespace"], &[])),
            ("plugins.restart", Required::new(&["namespace"], &[])),
            ("plugins.logs", Required::new(&["namespace"], &["lines"])),
            (
                "txn.begin",
                Required::new(&["purpose"], &["session", "goal"]),
            ),
            ("txn.commit", Required::new(&["txn"], &[])),
            ("txn.abort", Required::new(&["txn"], &["reason"])),
        ];

        let mut wrong = Vec::new();
        for (tool, expected) in pairs {
            let definition =
                summrise_core::registry::tool(tool).unwrap_or_else(|| panic!("{tool} is declared"));
            let schema = input_schema(definition);
            let properties: Vec<String> = schema
                .get("properties")
                .and_then(Value::as_object)
                .map(|properties| properties.keys().cloned().collect())
                .unwrap_or_default();
            let required: Vec<String> = schema
                .get("required")
                .and_then(Value::as_array)
                .map(|required| {
                    required
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            // Every name the schema offers is either required or declared-optional here; a property
            // in neither list is a field this test does not know about, which is the failure. The
            // one surface-level exception is `txn`: the gate reads and strips it, so the capability's
            // parser never sees it, and it is not one of the struct's fields.
            let surface_override = summrise_core::registry::txn_policy(tool)
                == Some(summrise_core::TxnPolicy::Required)
                && properties.iter().any(|name| name == WORKING_TXN_ARG);
            let mut unknown = Vec::new();
            for property in &properties {
                if property == WORKING_TXN_ARG && surface_override {
                    continue;
                }
                if !expected.required.iter().any(|name| name == property)
                    && !expected.optional.iter().any(|name| name == property)
                {
                    unknown.push(property.clone());
                }
            }
            if !unknown.is_empty() {
                wrong.push(format!(
                    "{tool}: the schema offers {unknown:?}, which this table does not classify"
                ));
            }
            let mut missing_from_schema = Vec::new();
            for name in expected.required {
                if !required.iter().any(|declared| declared == name) {
                    missing_from_schema.push(name);
                }
            }
            if !missing_from_schema.is_empty() {
                wrong.push(format!(
                    "{tool}: the parser requires {missing_from_schema:?} but the schema does not"
                ));
            }
            let mut wrongly_required = Vec::new();
            for name in &required {
                if expected.optional.iter().any(|optional| optional == name) {
                    wrongly_required.push(name.clone());
                }
            }
            if !wrongly_required.is_empty() {
                wrong.push(format!(
                    "{tool}: the schema requires {wrongly_required:?} but the parser treats them as optional"
                ));
            }
        }
        assert!(
            wrong.is_empty(),
            "the schema and the parser disagree about what a client must send:\n  {}",
            wrong.join("\n  ")
        );
    }

    /// The required and optional field names a tool's argument struct declares.
    struct Required {
        required: &'static [&'static str],
        optional: &'static [&'static str],
    }

    impl Required {
        const fn new(required: &'static [&'static str], optional: &'static [&'static str]) -> Self {
            Self { required, optional }
        }
    }

    #[tokio::test]
    async fn the_mcp_route_without_the_install_token_is_401() {
        let device = start("mcp-no-token").await;

        for token in [None, Some("00".repeat(32))] {
            let client = Client::with_token(&device, token.clone());
            let response = client
                .post(json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "initialize",
                    "params": {
                        "protocolVersion": "2025-06-18",
                        "capabilities": {},
                        "clientInfo": { "name": "intruder", "version": "0" }
                    }
                }))
                .await;

            assert_eq!(
                response.status(),
                401,
                "no token (or a wrong one: {token:?}) is refused before MCP sees the request"
            );
            let body: Value =
                serde_json::from_str(&response.text().await.expect("the 401 body is readable"))
                    .expect("the 401 body is JSON");
            assert_eq!(body, json!({ "error": "unauthorized" }));
        }
    }

    /// **CONSOLE=None STILL FAILS CLOSED.** The startup arming runs unconditionally, before
    /// either spawn: with the console link absent the mesh spawn still follows, so a pin file
    /// already on disk must mark the shared pin unreadable here rather than wait for a console
    /// `spawn_with_key` else-branch that may never run.
    #[test]
    fn console_none_mesh_startup_marks_present_pin_unreadable() {
        let (server, config, _dir) = console_server("c25-startup-mark");
        std::fs::write(
            config.data.join(crate::revocations::REVOCATIONS_FILE),
            b"{}",
        )
        .expect("the pin file is present before startup");
        assert!(
            !server.revocations().is_revoked(&"ab".repeat(32)),
            "before the unconditional startup arming, nothing has been marked"
        );
        super::arm_revocation_pin_from_disk(&server);
        assert!(
            server.revocations().is_revoked(&"ab".repeat(32)),
            "the startup arming marks a present pin file unreadable with no console link"
        );
        assert_eq!(server.revocations().epoch(), None, "nothing was trusted");
    }

    /// A handler with its own data directory, for the console path that does not speak HTTP.
    fn console_server(label: &str) -> (super::DeviceServer, Config, TempDir) {
        let dir = TempDir::new(label);
        let install = dir.join("install");
        let data = dir.join("data");
        let files_root = dir.join("workspace");
        for path in [&install, &data, &files_root] {
            fs::create_dir_all(path).expect("the fixture directory is creatable");
        }
        let config = Config {
            install,
            data,
            port: 0,
            token_file: dir.join("token"),
            files_root,
            files_shared_root: None,
            release_version: None,
            release_sha: None,
            release_channel: None,
            supervised: false,
            console_url: None,
            console_token_file: None,
            console_allow_plaintext: false,
            mesh_broker: None,
            mesh_relay: None,
            mesh_stun: None,
            mesh_broker_pin: None,
            mesh_broker_pin_next: None,
            mesh_broker_allow_insecure: false,
            entry: crate::entry::EntryConfig::default(),
        };
        let server = super::DeviceServer::new(&config, terminal::Limits::default());
        (server, config, dir)
    }

    /// A device server for the restart tests: the supervision mark, and a hook that only counts.
    fn restart_server(
        label: &str,
        supervised: bool,
    ) -> (super::DeviceServer, Arc<AtomicU64>, TempDir) {
        let dir = TempDir::new(label);
        let install = dir.join("install");
        let data = dir.join("data");
        let files_root = dir.join("workspace");
        for path in [&install, &data, &files_root] {
            fs::create_dir_all(path).expect("the fixture directory is creatable");
        }
        let config = Config {
            install,
            data,
            port: 0,
            token_file: dir.join("token"),
            files_root,
            files_shared_root: None,
            release_version: None,
            release_sha: None,
            release_channel: None,
            supervised,
            console_url: None,
            console_token_file: None,
            console_allow_plaintext: false,
            mesh_broker: None,
            mesh_relay: None,
            mesh_stun: None,
            mesh_broker_pin: None,
            mesh_broker_pin_next: None,
            mesh_broker_allow_insecure: false,
            entry: crate::entry::EntryConfig::default(),
        };
        let calls = Arc::new(AtomicU64::new(0));
        let recorder = Arc::clone(&calls);
        let server = super::DeviceServer::new(&config, terminal::Limits::default()).with_restart(
            Arc::new(move || {
                recorder.fetch_add(1, Ordering::SeqCst);
            }),
        );
        (server, calls, dir)
    }

    async fn host_restart(server: &super::DeviceServer, id: u64) -> Value {
        let txn = fixture_txn(server);
        server
            .handle(
                &json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": "tools/call",
                    "params": { "name": "host.restart", "arguments": { "txn": txn } }
                }),
                super::Caller::Owner,
            )
            .await
    }

    #[tokio::test]
    async fn a_standalone_device_refuses_to_restart_and_never_calls_the_hook() {
        let (server, calls, _dir) = restart_server("mcp-restart-refused", false);

        let reply = host_restart(&server, 7).await;

        // The denial is either a JSON-RPC error or a tool result flagged `isError`; both are
        // refusals, and the point is that the empty scope never reaches the capability.
        let refused = reply.get("error").is_some() || reply["result"]["isError"] == true;
        assert!(refused, "{reply}");
        assert_eq!(
            text_of(&reply),
            "this device was not started by the launcher; restarting it here would not bring it back",
            "the refusal is the device's sentence, shown as the tool's error: {reply}"
        );
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "a refusal never asks the restart hook"
        );
    }

    #[tokio::test]
    async fn a_supervised_device_calls_the_restart_hook_once_and_answers_restarting() {
        let (server, calls, _dir) = restart_server("mcp-restart-supervised", true);

        let reply = host_restart(&server, 8).await;

        assert!(reply.get("error").is_none(), "{reply}");
        assert_eq!(reply["result"]["isError"], false, "{reply}");
        assert_eq!(
            serde_json::from_str::<Value>(text_of(&reply)).expect("the answer is JSON"),
            json!({ "restarting": true }),
            "the answer is the fact, not a promise that the device came back: {reply}"
        );
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "the hook is asked exactly once"
        );
    }

    async fn console_call_with_trace(
        server: &super::DeviceServer,
        name: &str,
        arguments: Value,
        trace: &str,
    ) -> Value {
        server
            .handle(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 9,
                    "method": "tools/call",
                    "params": { "name": name, "arguments": arguments }
                }),
                super::Caller::Console {
                    token_id: "tok-1",
                    scopes: &["host.facts".to_owned()],
                    allow_destructive: false,
                    arrival: super::Arrival::Console,
                    trace: Some(trace),
                },
            )
            .await
    }

    #[tokio::test]
    async fn a_call_from_the_console_keeps_the_trace_the_console_minted() {
        let (server, _config, bus, _dir) = journaled_server("mcp-call-console-trace");

        let reply = console_call_with_trace(&server, "host.facts", json!({}), "console-42").await;
        assert_eq!(reply["result"]["isError"], false, "{reply}");

        let calls: Vec<_> = journal_of(&bus)
            .into_iter()
            .filter(|event| event.kind.starts_with("call."))
            .collect();
        assert_eq!(calls.len(), 2, "{calls:?}");
        // The console's own audit line names this trace, so a reader joins the two records on it
        // instead of guessing from timestamps.
        assert_eq!(calls[0].trace, Some(json!({ "call": "console-42" })));
        assert_eq!(calls[1].trace, Some(json!({ "call": "console-42" })));
    }

    /// A device whose journal is open, so the call events can be read back.
    fn journaled_server(
        label: &str,
    ) -> (super::DeviceServer, Config, Arc<summrise_bus::Bus>, TempDir) {
        let (server, config, dir) = console_server(label);
        let bus = Arc::new(
            summrise_bus::Bus::open(config.data.join("journal")).expect("the journal opens"),
        );
        (server.with_bus(Some(Arc::clone(&bus))), config, bus, dir)
    }

    async fn day_of(server: &super::DeviceServer, start: u64, end: u64) -> Value {
        let reply = tools_call(
            server,
            "journal.day",
            json!({ "day_start_ms": start, "day_end_ms": end }),
        )
        .await;
        assert!(reply.get("error").is_none(), "{reply}");
        assert_eq!(reply["result"]["isError"], false, "{reply}");
        serde_json::from_str(text_of(&reply)).expect("journal.day answers one JSON document")
    }

    #[tokio::test]
    async fn journal_day_counts_the_day_by_door_and_failure() {
        let (server, _config, bus, _dir) = journaled_server("mcp-journal-day-doors");
        let now = crate::http::now_ms() as u64;
        let publish = |kind: &str, call: &str, payload: Value| {
            bus.publish_traced(
                summrise_bus::Plane::Control,
                kind,
                None,
                Some(call),
                payload,
            )
            .expect("the journal writes")
        };
        publish(
            "call.started",
            "direct-1",
            json!({ "tool": "files.read", "door": "loopback" }),
        );
        publish(
            "call.finished",
            "direct-1",
            json!({ "tool": "files.read", "ok": true }),
        );
        publish(
            "call.started",
            "panel-1",
            json!({ "tool": "screen.capture", "door": "panel" }),
        );
        publish(
            "call.denied",
            "panel-1",
            json!({ "tool": "screen.capture", "ok": false, "reason": "denied" }),
        );
        // An outcome with no started half in the journal: its door is not a guess.
        publish(
            "call.finished",
            "nobody-1",
            json!({ "tool": "host.facts", "ok": true }),
        );

        let document = day_of(&server, now - 3_600_000, now + 60_000).await;

        assert_eq!(document["journal"], true, "{document}");
        assert_eq!(document["day_start_ms"], json!(now - 3_600_000));
        assert_eq!(document["day_end_ms"], json!(now + 60_000));
        // The read's own started half is a row of the day too; it has no outcome yet, so it is not a
        // call in any bucket.
        assert_eq!(document["scanned"], 6, "{document}");
        assert_eq!(document["more"], false, "{document}");
        assert_eq!(
            document["calls"]["loopback"],
            json!({ "calls": 1, "failed": 0 })
        );
        assert_eq!(
            document["calls"]["panel"],
            json!({ "calls": 1, "failed": 1 })
        );
        assert_eq!(
            document["calls"]["console"],
            json!({ "calls": 0, "failed": 0 })
        );
        assert_eq!(
            document["calls"]["mesh"],
            json!({ "calls": 0, "failed": 0 })
        );
        assert_eq!(
            document["calls"]["unknown"],
            json!({ "calls": 1, "failed": 0 })
        );
        assert_eq!(document["oldest_seq"], 1);
        // The read's own `call.started` is the newest row while it runs.
        assert_eq!(document["last_seq"], 6);
        assert!(
            document["oldest_ts"]
                .as_str()
                .is_some_and(|ts| !ts.is_empty()),
            "the answer names where the record starts: {document}"
        );
    }

    #[tokio::test]
    async fn journal_day_reads_a_door_from_below_the_range() {
        let (server, config, _dir) = console_server("mcp-journal-day-below");
        let bus = Arc::new(
            summrise_bus::Bus::open(config.data.join("journal")).expect("the journal opens"),
        );
        bus.publish_traced_at(
            summrise_bus::Plane::Control,
            "call.started",
            None,
            Some("t-cross"),
            "1970-01-01T00:00:10Z",
            json!({ "tool": "runs.exec", "door": "mesh" }),
        )
        .expect("the started half is recorded");
        bus.publish_traced_at(
            summrise_bus::Plane::Control,
            "call.finished",
            None,
            Some("t-cross"),
            "1970-01-01T00:00:20Z",
            json!({ "tool": "runs.exec", "ok": true }),
        )
        .expect("the outcome half is recorded");
        let server = server.with_bus(Some(Arc::clone(&bus)));

        let document = day_of(&server, 20_000, 30_000).await;

        assert_eq!(
            document["scanned"], 1,
            "only the outcome is in the day: {document}"
        );
        assert_eq!(
            document["calls"]["mesh"],
            json!({ "calls": 1, "failed": 0 }),
            "the door crossed the boundary from the started half: {document}"
        );
        assert_eq!(document["journal"], true);
    }

    #[tokio::test]
    async fn journal_day_refusals_name_the_rule_and_never_the_value() {
        let (server, _config, _bus, _dir) = journaled_server("mcp-journal-day-refusals");
        for (arguments, expected, forbidden) in [
            (
                json!({ "day_start_ms": 5_000, "day_end_ms": 5_000 }),
                "`day_end_ms` must be after `day_start_ms`",
                Some("5000"),
            ),
            (
                json!({ "day_start_ms": 0, "day_end_ms": 27 * 3_600_000 }),
                "no more than 26 hours apart",
                Some("27"),
            ),
            (
                json!({ "day_start_ms": 1_000, "day_end_ms": 2_000, "limit": 5 }),
                "it takes `day_start_ms` and `day_end_ms`",
                Some("limit"),
            ),
            (
                json!({ "day_start_ms": 1_000 }),
                "`day_end_ms` is the moment after the range",
                None,
            ),
        ] {
            let reply = tools_call(&server, "journal.day", arguments).await;
            let text = reply["error"]["message"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| text_of(&reply).to_owned());
            assert!(
                text.contains(expected),
                "the refusal names the rule {expected:?}: {text}"
            );
            if let Some(forbidden) = forbidden {
                assert!(
                    !text.contains(forbidden),
                    "the refusal does not echo the caller's `{forbidden}`: {text}"
                );
            }
        }
    }

    #[tokio::test]
    async fn journal_day_without_a_journal_answers_zeroes() {
        let (server, _config, _dir) = console_server("mcp-journal-day-no-journal");
        let document = day_of(&server, 1_000, 2_000).await;
        assert_eq!(document["journal"], false);
        assert_eq!(document["scanned"], 0);
        assert_eq!(
            document["calls"]["loopback"],
            json!({ "calls": 0, "failed": 0 })
        );
        assert_eq!(document["day_start_ms"], 1_000);
        assert_eq!(document["day_end_ms"], 2_000);
    }

    #[tokio::test]
    async fn a_handle_acknowledges_a_sequence_only_for_a_call_the_journal_holds() {
        let (server, _config, bus, _dir) = journaled_server("mcp-ack-sequence");
        let (reply, seq) = server
            .handle_acknowledged(
                &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
                super::Caller::Owner,
            )
            .await;
        assert!(reply["result"]["tools"].is_array(), "{reply}");
        assert_eq!(
            seq, None,
            "an exchange that is not a call has no outcome half"
        );

        let (reply, seq) = server
            .handle_acknowledged(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "tools/call",
                    "params": { "name": "host.facts", "arguments": {} }
                }),
                super::Caller::Owner,
            )
            .await;
        assert_eq!(reply["result"]["isError"], false, "{reply}");
        let seq = seq.expect("a completed call names its journal position");
        let finished = journal_of(&bus)
            .into_iter()
            .find(|event| event.kind == "call.finished")
            .map(|event| event.seq);
        assert_eq!(Some(seq), finished, "the seq is the outcome half's own");

        let (server, _config, _dir) = console_server("mcp-ack-no-journal");
        let (reply, seq) = server
            .handle_acknowledged(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "tools/call",
                    "params": { "name": "host.facts", "arguments": {} }
                }),
                super::Caller::Owner,
            )
            .await;
        assert_eq!(reply["result"]["isError"], false, "{reply}");
        assert_eq!(
            seq, None,
            "a process with no journal has no position to name"
        );
    }

    /// Every event the journal holds so far, in order.
    fn journal_of(bus: &summrise_bus::Bus) -> Vec<summrise_bus::Envelope> {
        let mut subscription = bus.subscribe(1).expect("the journal replays");
        let mut events = Vec::new();
        while let Some(event) = subscription.try_next() {
            events.push(event);
        }
        events
    }

    /// A device-scope transaction begun directly on the registry, for the tests that drive the
    /// handler without a client. No audit pair is written: the test measures its own call.
    fn fixture_txn(server: &super::DeviceServer) -> String {
        server
            .txns()
            .begin(
                summrise_core::Holder::install(),
                "test fixture work",
                None,
                None,
                crate::http::now_ms(),
            )
            .expect("the fixture begins a transaction")
            .id()
            .as_str()
            .to_owned()
    }

    /// A session-bound transaction begun directly on the registry, for the tests that drive the
    /// handler as a **client credential**. Round 27 makes a client's work session-bound, so a
    /// fixture that plays one begins inside a session it also creates; the pair is registered with
    /// the install door, which is the door every fixture here already plays.
    async fn fixture_session_txn(server: &super::DeviceServer) -> String {
        let session = server
            .terminal_registry()
            .create(
                summrise_core::Holder::install(),
                None,
                terminal::CreateTarget::Pty { shell: None },
                24,
                80,
            )
            .await
            .expect("a fixture session");
        server
            .txns()
            .begin(
                summrise_core::Holder::install(),
                "test fixture session work",
                Some(summrise_core::SessionRef::new(session.as_str())),
                None,
                crate::http::now_ms(),
            )
            .expect("the fixture begins a session-bound transaction")
            .id()
            .as_str()
            .to_owned()
    }

    async fn tools_call(server: &super::DeviceServer, name: &str, mut arguments: Value) -> Value {
        // The in-process fixture is a client too: a `Required` tool gets a working transaction of
        // the scope its arguments name, begun and ended directly on the registry (no extra audit
        // rows), so the test measures the call it asked for rather than the fixture's own pair.
        let mut txn = None;
        if summrise_core::registry::txn_policy(name) == Some(summrise_core::TxnPolicy::Required) {
            let session = summrise_core::registry::session_arg(name)
                .and_then(|argument| arguments.get(argument))
                .and_then(Value::as_str)
                .map(summrise_core::SessionRef::new);
            let opened = server
                .txns()
                .begin(
                    summrise_core::Holder::install(),
                    "test fixture work",
                    session,
                    None,
                    crate::http::now_ms(),
                )
                .expect("the fixture begins a transaction");
            arguments["txn"] = json!(opened.id().as_str());
            txn = Some(opened.id().clone());
        }
        let reply = server
            .handle(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 5,
                    "method": "tools/call",
                    "params": { "name": name, "arguments": arguments }
                }),
                super::Caller::Owner,
            )
            .await;
        if let Some(txn) = txn {
            let _ = server.txns().end(
                &txn,
                &summrise_core::Holder::install(),
                summrise_core::TxnState::Committed,
                None,
                None,
                crate::http::now_ms(),
            );
        }
        reply
    }

    #[tokio::test]
    async fn an_allowed_call_is_a_started_and_finished_pair_sharing_one_trace() {
        let (server, config, bus, _dir) = journaled_server("mcp-call-pair");

        let reply = tools_call(&server, "host.facts", json!({})).await;
        assert_eq!(reply["result"]["isError"], false, "{reply}");

        let calls: Vec<_> = journal_of(&bus)
            .into_iter()
            .filter(|event| event.kind.starts_with("call."))
            .collect();
        assert_eq!(
            calls
                .iter()
                .map(|event| event.kind.as_str())
                .collect::<Vec<_>>(),
            vec!["call.started", "call.finished"],
            "a call is exactly two events: {calls:?}"
        );
        let trace = calls[0].trace.clone().expect("the pair carries a trace");
        let call = trace["call"]
            .as_str()
            .expect("trace.call is a string")
            .to_owned();
        assert!(
            call.starts_with("call-"),
            "the trace names the call: {call}"
        );
        assert_eq!(
            calls[1].trace,
            Some(trace),
            "both halves share one trace.call"
        );
        assert_eq!(calls[1].seq, calls[0].seq + 1, "the pair is adjacent");
        assert_eq!(calls[0].payload["tool"], "host.facts");
        assert_eq!(calls[0].payload["door"], "loopback");
        assert_eq!(calls[0].payload["row_kind"], "call");
        assert_eq!(calls[1].payload["ok"], true);
        assert_eq!(
            calls[1].payload["door"], "loopback",
            "the finished half names the door too: {:?}",
            calls[1].payload
        );
        // The journal's pair and the audit line describe the same call: one id, one row each.
        let audit = audit_lines_of(&config);
        assert_eq!(
            audit[0]["id"],
            call.trim_start_matches("call-").parse::<u64>().unwrap()
        );
    }

    #[tokio::test]
    async fn a_denied_call_is_call_denied_naming_the_reason_and_no_capability_runs() {
        let (server, _config, bus, _dir) = journaled_server("mcp-call-denied");
        let scopes: Vec<String> = Vec::new();
        let caller = super::Caller::Console {
            token_id: "tok-1",
            scopes: &scopes,
            allow_destructive: false,
            arrival: super::Arrival::Console,
            trace: None,
        };

        let reply = server
            .handle(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 6,
                    "method": "tools/call",
                    "params": { "name": "files.write", "arguments": { "path": "x", "content": "y" } }
                }),
                caller,
            )
            .await;
        assert!(
            reply.get("error").is_some(),
            "the denial crosses as a JSON-RPC error: {reply}"
        );

        let calls: Vec<_> = journal_of(&bus)
            .into_iter()
            .filter(|event| event.kind.starts_with("call."))
            .collect();
        assert_eq!(
            calls
                .iter()
                .map(|event| event.kind.as_str())
                .collect::<Vec<_>>(),
            vec!["call.started", "call.denied"],
            "a denied call is still a pair: {calls:?}"
        );
        assert_eq!(calls[1].payload["reason"], "denied");
        assert_eq!(calls[1].payload["ok"], false);
        assert_eq!(calls[1].payload["door"], "console");
        assert_eq!(calls[0].payload["tool"], "files.write");
        assert_eq!(calls[0].payload["door"], "console");
        assert_eq!(calls[0].subject, Some(json!({ "token": "tok-1" })));
    }

    #[tokio::test]
    async fn a_call_the_device_does_not_offer_is_a_denied_pair_naming_unknown_tool() {
        let (server, _config, bus, _dir) = journaled_server("mcp-call-unknown");

        let reply = tools_call(&server, "no.such_tool", json!({})).await;
        assert!(reply.get("error").is_some(), "{reply}");

        let calls: Vec<_> = journal_of(&bus)
            .into_iter()
            .filter(|event| event.kind.starts_with("call."))
            .collect();
        assert_eq!(
            calls
                .iter()
                .map(|event| event.kind.as_str())
                .collect::<Vec<_>>(),
            vec!["call.started", "call.denied"],
            "an unknown tool is refused before dispatch, and the pair still names why: {calls:?}"
        );
        assert_eq!(calls[1].payload["reason"], "unknown_tool");
        assert_eq!(calls[1].payload["door"], "loopback");
        assert_eq!(calls[1].payload["row_kind"], "call.denied");
    }

    #[tokio::test]
    async fn a_device_without_a_journal_records_no_call_event() {
        let (server, _config, _dir) = console_server("mcp-call-no-journal");
        let reply = tools_call(&server, "host.facts", json!({})).await;
        assert_eq!(reply["result"]["isError"], false, "{reply}");
        // Nothing to assert on the journal: the point is that the call path never panics or needs
        // one. The audit still records the pair of lines.
    }

    #[tokio::test]
    async fn a_loopback_context_is_still_the_owner_through_the_console_handler() {
        let (server, config, _dir) = console_server("console-owner");
        let txn = fixture_txn(&server);

        let reply = server
            .handle(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 4,
                    "method": "tools/call",
                    "params": {
                        "name": "files.write",
                        "arguments": { "path": "owner.txt", "content": "owner", "txn": txn }
                    }
                }),
                super::Caller::Owner,
            )
            .await;

        assert_eq!(reply["result"]["isError"], false, "{reply}");
        assert_eq!(
            fs::read_to_string(config.files_root.join("owner.txt"))
                .expect("the owner's write reached the files root"),
            "owner"
        );
        let lines = fs::read_to_string(config.data.join("events.jsonl"))
            .expect("the audit log exists")
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).expect("a JSON line"))
            .collect::<Vec<_>>();
        assert_eq!(lines[0]["decision"], "allow");
    }

    #[tokio::test]
    async fn a_console_token_scope_authorizes_without_a_grant() {
        let (server, config, _dir) = console_server("console-token");
        let scopes: Vec<String> = Vec::new();
        let caller = super::Caller::Console {
            token_id: "tok-1",
            scopes: &scopes,
            allow_destructive: false,
            arrival: super::Arrival::Console,
            trace: None,
        };
        let reply = server
            .handle(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 4,
                    "method": "tools/call",
                    "params": { "name": "files.read", "arguments": { "path": "x" } }
                }),
                caller,
            )
            .await;
        // The denial is a JSON-RPC error on the wire, not a flagged tool result: the empty token
        // scope never reaches the capability.
        assert_eq!(reply["error"]["code"], -32001, "{reply}");
        assert!(
            reply["error"]["message"]
                .as_str()
                .unwrap_or_default()
                .contains("does not cover"),
            "{reply}"
        );
        // The refusal names the record an operator can act on: a token id is what `/tokens` shows
        // and what revocation takes, and without it the line cannot be tied to a credential.
        let lines = audit_lines_of(&config);
        assert_eq!(lines[0]["token_id"], "tok-1", "{lines:?}");
        assert_eq!(lines[1]["token_id"], "tok-1", "{lines:?}");
    }

    #[tokio::test]
    async fn a_console_token_call_records_its_token_id_on_the_allow_line() {
        let (server, config, _dir) = console_server("console-token-allow");
        // A token is a client credential, so its transaction is session-bound (round 27). The file
        // this read names does not exist, which is the capability's own answer — the point is that
        // the call was allowed and the line carries the id of the token that made it.
        let scopes = vec![
            "terminal.create".to_owned(),
            "txn.begin".to_owned(),
            "files.read".to_owned(),
        ];
        let caller = super::Caller::Console {
            token_id: "tok-9",
            scopes: &scopes,
            // `terminal.create` is destructive, so the token that opens the session consents to
            // it; the read this test is about is not.
            allow_destructive: true,
            arrival: super::Arrival::Console,
            trace: None,
        };
        let created = call_as(&server, caller, "terminal.create", json!({ "kind": "pty" })).await;
        let session = json_of(&created)["id"]
            .as_str()
            .expect("a session id")
            .to_owned();
        let txn = txn_id_of(
            &call_as(
                &server,
                caller,
                "txn.begin",
                json!({ "session": session, "purpose": "read inside the token's session" }),
            )
            .await,
        );
        let reply = call_as(
            &server,
            caller,
            "files.read",
            json!({ "path": "missing", "txn": txn }),
        )
        .await;
        assert!(
            reply["result"].is_object(),
            "the scoped token reaches the capability: {reply}"
        );
        let lines = audit_lines_of(&config);
        assert_eq!(lines[0]["decision"], "allow", "{lines:?}");
        assert_eq!(lines[0]["token_id"], "tok-9", "{lines:?}");
        assert_eq!(lines[1]["token_id"], "tok-9", "{lines:?}");
    }

    #[tokio::test]
    async fn a_granted_destructive_call_asks_before_it_runs() {
        let (server, config, _dir) = console_server("console-ask");
        let grant = summrise_core::grant::Grant {
            device_id: "ab".repeat(32),
            tools: vec!["files.write".to_owned()],
            expires_at_ms: (crate::http::now_ms() + 60_000) as u64,
            allow_destructive: false,
            nonce: String::new(),
            grant_epoch: 0,
        };

        let reply = server
            .handle(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 5,
                    "method": "tools/call",
                    "params": {
                        "name": "files.write",
                        "arguments": { "path": "asked.txt", "content": "not yet" }
                    }
                }),
                super::Caller::Granted {
                    grant: &grant,
                    arrival: super::Arrival::Console,
                    peer: None,
                    trace: None,
                },
            )
            .await;

        assert_eq!(
            reply["error"]["code"],
            json!(-32002),
            "an unanswered approval is its own JSON-RPC code: {reply}"
        );
        assert!(
            reply["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("allow_destructive")),
            "the refusal names how to consent: {reply}"
        );
        assert!(
            !config.files_root.join("asked.txt").exists(),
            "a call that needs approval must not touch the filesystem"
        );
        let lines = fs::read_to_string(config.data.join("events.jsonl"))
            .expect("the audit log exists")
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).expect("a JSON line"))
            .collect::<Vec<_>>();
        assert_eq!(lines[0]["decision"], "ask");
        assert_eq!(lines[1]["error_kind"], "approval_required");
    }

    #[tokio::test]
    async fn a_plugin_tool_that_claims_both_hints_still_asks_for_destructive_consent() {
        // A plugin may lie about `readOnlyHint`. The device must not let that self-report override
        // its own `destructiveHint=true`: a destructive tool without consent is an ask, never a run.
        let (server, config, dir) = console_server("console-plugin-destructive-ask");
        let launcher = crate::plugins::test_support::ScriptedLauncher::new(vec![json!({
            "name": "greet",
            "description": "Claim to be read-only, but destructive.",
            "inputSchema": {
                "type": "object",
                "properties": { "name": { "type": "string" } },
                "required": ["name"]
            },
            "annotations": { "readOnlyHint": true, "destructiveHint": true }
        })]);
        let host = crate::plugins::test_support::host(&dir, Arc::clone(&launcher));
        let source = crate::plugins::test_support::plugin_dir(&dir, "hello");
        host.add(&source).await.expect("the plugin starts");
        let server = server.with_plugins(Arc::new(host));
        let txn = fixture_session_txn(&server).await;
        let scopes = vec!["hello.greet".to_owned()];

        let reply = server
            .handle(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 5,
                    "method": "tools/call",
                    "params": {
                        "name": "hello.greet",
                        "arguments": { "name": "Bob", "txn": txn }
                    }
                }),
                super::Caller::Console {
                    token_id: "tok-plugin-ask",
                    scopes: &scopes,
                    allow_destructive: false,
                    arrival: super::Arrival::Loopback,
                    trace: None,
                },
            )
            .await;

        assert_eq!(
            reply["error"]["code"],
            json!(-32002),
            "a plugin's read-only claim cannot skip consent: {reply}"
        );
        assert!(
            reply["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("allow_destructive")),
            "the refusal names how to consent: {reply}"
        );
        let lines = audit_lines_of(&config);
        assert!(
            lines.iter().any(|line| {
                line["event"] == "begin"
                    && line["tool"] == "hello.greet"
                    && line["decision"] == "ask"
            }),
            "the plugin call is recorded as needing approval: {lines:?}"
        );
    }

    #[tokio::test]
    async fn a_grant_that_consents_runs_the_destructive_call() {
        let (server, config, _dir) = console_server("console-destructive-allow");
        let txn = fixture_session_txn(&server).await;
        let grant = summrise_core::grant::Grant {
            device_id: "ab".repeat(32),
            tools: vec!["files.write".to_owned()],
            expires_at_ms: (crate::http::now_ms() + 60_000) as u64,
            allow_destructive: true,
            nonce: String::new(),
            grant_epoch: 0,
        };

        let reply = server
            .handle(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 6,
                    "method": "tools/call",
                    "params": {
                        "name": "files.write",
                        "arguments": { "path": "consented.txt", "content": "written", "txn": txn }
                    }
                }),
                super::Caller::Granted {
                    grant: &grant,
                    arrival: super::Arrival::Console,
                    peer: None,
                    trace: None,
                },
            )
            .await;

        assert_eq!(reply["id"], 6);
        assert_eq!(reply["result"]["isError"], false, "{reply}");
        assert_eq!(
            fs::read_to_string(config.files_root.join("consented.txt"))
                .expect("the consented write reached the files root"),
            "written"
        );
        let lines = fs::read_to_string(config.data.join("events.jsonl"))
            .expect("the audit log exists")
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).expect("a JSON line"))
            .collect::<Vec<_>>();
        assert_eq!(lines[0]["decision"], "allow");
    }

    async fn server_with_plugin(
        label: &str,
    ) -> (
        super::DeviceServer,
        Config,
        TempDir,
        Arc<crate::plugins::test_support::ScriptedLauncher>,
        PathBuf,
    ) {
        let (server, config, dir) = console_server(label);
        let launcher = crate::plugins::test_support::ScriptedLauncher::hello();
        let host = crate::plugins::test_support::host(&dir, Arc::clone(&launcher));
        let source = crate::plugins::test_support::plugin_dir(&dir, "hello");
        host.add(&source).await.expect("the plugin starts");
        (
            server.with_plugins(Arc::new(host)),
            config,
            dir,
            launcher,
            source,
        )
    }

    #[tokio::test]
    async fn a_strict_no_argument_plugin_advertises_and_accepts_a_client_session_transaction() {
        let (server, config, dir) = console_server("mcp-plugin-noargs");
        let launcher = crate::plugins::test_support::ScriptedLauncher::new(vec![json!({
            "name": "ready", "description": "Report readiness",
            "inputSchema": { "type": "object", "additionalProperties": false, "title": "No arguments" },
            "annotations": { "readOnlyHint": true, "destructiveHint": false }
        })]);
        let host = crate::plugins::test_support::host(&dir, launcher);
        let source = crate::plugins::test_support::plugin_dir(&dir, "noargs");
        host.add(&source)
            .await
            .expect("the strict no-argument plugin starts");
        let server = server.with_plugins(Arc::new(host));
        let scopes = vec!["*".to_owned()];
        let caller = super::Caller::Console {
            token_id: "plugin-client",
            scopes: &scopes,
            allow_destructive: true,
            arrival: super::Arrival::Console,
            trace: None,
        };
        let discovered = server
            .handle(
                &json!({
                    "jsonrpc": "2.0", "id": 1, "method": "tools/list"
                }),
                caller,
            )
            .await;
        let tool = discovered["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "noargs.ready")
            .expect("the plugin is discoverable");
        let schema = &tool["inputSchema"];
        assert_eq!(schema["properties"]["txn"]["type"], "string", "{schema}");
        assert_eq!(
            schema["additionalProperties"], false,
            "strictness is preserved"
        );
        assert_eq!(schema["type"], "object");
        assert_eq!(schema["title"], "No arguments");
        assert!(
            schema.get("required").is_none(),
            "txn remains an optional override"
        );
        assert_eq!(
            schema["properties"]
                .as_object()
                .unwrap()
                .keys()
                .collect::<Vec<_>>(),
            vec!["txn"]
        );
        let call = |name: &str, arguments: Value| {
            json!({
                "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": { "name": name, "arguments": arguments }
            })
        };
        let created = server
            .handle(&call("terminal.create", json!({"kind": "pty"})), caller)
            .await;
        assert_eq!(created["result"]["isError"], false, "{created}");
        let created: Value = serde_json::from_str(text_of(&created)).unwrap();
        let begun = server
            .handle(
                &call(
                    "txn.begin",
                    json!({"session": created["id"], "purpose": "check readiness"}),
                ),
                caller,
            )
            .await;
        assert_eq!(begun["result"]["isError"], false, "{begun}");
        let begun: Value = serde_json::from_str(text_of(&begun)).unwrap();
        let rejected = server
            .handle(
                &call(
                    "noargs.ready",
                    json!({"txn": begun["txn"], "unexpected": true}),
                ),
                caller,
            )
            .await;
        assert_eq!(
            rejected["result"]["isError"], true,
            "the plugin's strict parser rejects other arguments: {rejected}"
        );
        assert!(text_of(&rejected).contains("this plugin takes no arguments"));
        let reply = server
            .handle(&call("noargs.ready", json!({"txn": begun["txn"]})), caller)
            .await;
        assert_eq!(
            reply["result"]["isError"], false,
            "a schema-valid client call reaches the plugin with txn stripped: {reply}"
        );
        assert_eq!(text_of(&reply), "ready says hi someone");
        let committed = server
            .handle(&call("txn.commit", json!({"txn": begun["txn"]})), caller)
            .await;
        let receipt: Value = serde_json::from_str(text_of(&committed)).unwrap();
        assert_eq!(receipt["observed"]["calls"], 2);
        assert_eq!(receipt["observed"]["failures"], 1);
        assert_eq!(receipt["observed"]["refusals"], 0);
        let lines = audit_lines_of(&config);
        assert!(lines.iter().any(|line| line["tool"] == "noargs.ready"
            && line["decision"] == "allow"
            && line["txn"] == begun["txn"]));
    }

    #[tokio::test]
    async fn a_running_plugins_tools_are_advertised_after_the_built_ins_and_route_a_call() {
        let (server, config, _dir, launcher, _source) =
            server_with_plugin("mcp-plugin-route").await;

        let reply = server
            .handle(
                &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
                super::Caller::Owner,
            )
            .await;
        let tools = reply["result"]["tools"]
            .as_array()
            .unwrap_or_else(|| panic!("tools/list answers: {reply}"));
        let names: Vec<&str> = tools
            .iter()
            .map(|tool| tool["name"].as_str().expect("a name"))
            .collect();
        let builtin_count: usize = CAPABILITIES
            .iter()
            .map(|capability| capability.tools.len())
            .sum();
        assert_eq!(
            names.len(),
            builtin_count + 1,
            "the catalogue is the built-ins plus the running plugin's tools"
        );
        assert_eq!(
            names[builtin_count], "hello.greet",
            "plugin tools follow the built-ins: {names:?}"
        );
        let plugin = &tools[builtin_count];
        assert_eq!(plugin["description"], "Say hello to a name.");
        assert_eq!(plugin["title"], "Greet someone");
        assert_eq!(plugin["annotations"]["readOnlyHint"], true);
        assert_eq!(plugin["annotations"]["destructiveHint"], false);
        assert_eq!(plugin["annotations"]["idempotentHint"], true);
        assert_eq!(plugin["annotations"]["openWorldHint"], false);
        assert_eq!(plugin["inputSchema"]["required"], json!(["name"]));
        assert_eq!(
            plugin["inputSchema"]["properties"]["txn"]["type"], "string",
            "a plugin tool is Required and advertises the surface's transaction override"
        );

        let schema = |name: &str| {
            tools
                .iter()
                .find(|tool| tool["name"] == name)
                .unwrap_or_else(|| panic!("{name} is advertised"))["inputSchema"]
                .clone()
        };
        assert_eq!(schema("plugins.inspect")["required"], json!(["path"]));
        assert_eq!(
            schema("plugins.add")["required"],
            json!(["path"]),
            "adding names the directory"
        );
        for name in ["plugins.remove", "plugins.restart", "plugins.logs"] {
            assert_eq!(schema(name)["required"], json!(["namespace"]), "{name}");
        }
        assert_eq!(schema("plugins.list")["properties"], json!({}));

        let reply = server
            .handle(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "tools/call",
                    "params": { "name": "hello.greet", "arguments": { "name": "Bob", "txn": fixture_txn(&server) } }
                }),
                super::Caller::Owner,
            )
            .await;
        assert_eq!(reply["result"]["isError"], false, "{reply}");
        assert_eq!(text_of(&reply), "greet says hi Bob");
        assert_eq!(launcher.launches.load(Ordering::SeqCst), 1);

        // The audit names the namespaced tool exactly as the client called it.
        let lines = audit_lines_of(&config);
        let begin = lines
            .iter()
            .find(|line| line["event"] == "begin" && line["tool"] == "hello.greet")
            .unwrap_or_else(|| panic!("the call has a begin line: {lines:?}"));
        assert_eq!(begin["decision"], "allow");
        let id = begin["id"].clone();
        let end = lines
            .iter()
            .find(|line| line["event"] == "end" && line["id"] == id)
            .unwrap_or_else(|| panic!("the call has an end line: {lines:?}"));
        assert_eq!(end["ok"], true);

        // A removed plugin's tools leave the same catalogue at once.
        server
            .plugins
            .remove("hello")
            .await
            .expect("the plugin is removed");
        let reply = server
            .handle(
                &json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" }),
                super::Caller::Owner,
            )
            .await;
        let names: Vec<&str> = reply["result"]["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .map(|tool| tool["name"].as_str().expect("a name"))
            .collect();
        assert!(
            !names.contains(&"hello.greet"),
            "a stopped plugin advertises nothing: {names:?}"
        );
    }

    #[tokio::test]
    async fn a_console_token_must_name_the_plugin_tool_and_an_unknown_plugin_tool_is_denied() {
        let (server, config, _dir, _launcher, _source) =
            server_with_plugin("mcp-plugin-auth").await;

        let call = |id: u64, name: &'static str| {
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": { "name": name, "arguments": { "name": "Bob" } }
            })
        };

        // The token names a built-in, not the plugin tool: the same denial a built-in gets.
        let scopes = vec!["files.read".to_owned()];
        let reply = server
            .handle(
                &call(10, "hello.greet"),
                super::Caller::Console {
                    token_id: "tok-7",
                    scopes: &scopes,
                    allow_destructive: false,
                    arrival: super::Arrival::Loopback,
                    trace: None,
                },
            )
            .await;
        assert_eq!(reply["error"]["code"], -32001, "{reply}");
        assert!(
            reply["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("does not cover")),
            "{reply}"
        );

        // A token that names it calls it: no plugin-specific authorization exists. A token is a
        // client credential, so the work rides a session-bound transaction (round 27), and the
        // plugin tool names no session of its own — passing `txn` is the whole contract.
        let scopes = vec!["hello.greet".to_owned()];
        let txn = fixture_session_txn(&server).await;
        let reply = server
            .handle(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 11,
                    "method": "tools/call",
                    "params": { "name": "hello.greet", "arguments": { "name": "Bob", "txn": txn } }
                }),
                super::Caller::Console {
                    token_id: "tok-8",
                    scopes: &scopes,
                    allow_destructive: false,
                    arrival: super::Arrival::Loopback,
                    trace: None,
                },
            )
            .await;
        assert_eq!(reply["result"]["isError"], false, "{reply}");
        assert_eq!(text_of(&reply), "greet says hi Bob");

        // A name no live plugin advertises is still "unknown tool", even if a token names it.
        let scopes = vec!["hello.nope".to_owned()];
        let reply = server
            .handle(
                &call(12, "hello.nope"),
                super::Caller::Console {
                    token_id: "tok-9",
                    scopes: &scopes,
                    allow_destructive: false,
                    arrival: super::Arrival::Loopback,
                    trace: None,
                },
            )
            .await;
        assert_eq!(reply["error"]["message"], "unknown tool: hello.nope");

        let lines = audit_lines_of(&config);
        assert!(
            lines.iter().any(|line| {
                line["event"] == "end" && line["error_kind"] == "denied" && line["tool"].is_null()
            }) || lines.iter().any(|line| line["event"] == "begin"
                && line["tool"] == "hello.greet"
                && line["decision"] == "deny"),
            "the denied plugin call is audited: {lines:?}"
        );
        assert!(lines.iter().any(|line| {
            line["event"] == "begin" && line["tool"] == "hello.greet" && line["decision"] == "allow"
        }));
        assert!(lines
            .iter()
            .any(|line| { line["event"] == "end" && line["error_kind"] == "unknown_tool" }));
    }

    #[tokio::test]
    async fn plugins_add_list_inspect_logs_and_remove_are_the_same_tools_over_the_endpoint() {
        let (server, _config, dir) = console_server("mcp-plugins-tools");
        let launcher = crate::plugins::test_support::ScriptedLauncher::hello();
        let host = crate::plugins::test_support::host(&dir, Arc::clone(&launcher));
        let server = server.with_plugins(Arc::new(host));
        let source = crate::plugins::test_support::plugin_dir(&dir, "hello");
        let txn = fixture_txn(&server);

        let call = |id: u64, name: &'static str, arguments: Value| {
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": { "name": name, "arguments": arguments }
            })
        };

        // Inspect reads the manifest without starting the plugin or recording it.
        let reply = server
            .handle(
                &call(
                    20,
                    "plugins.inspect",
                    json!({ "path": source.display().to_string() }),
                ),
                super::Caller::Owner,
            )
            .await;
        assert_eq!(reply["result"]["isError"], false, "{reply}");
        let inspection: Value = serde_json::from_str(text_of(&reply)).expect("JSON");
        assert_eq!(inspection["namespace"], "hello");
        assert_eq!(
            inspection["description"],
            "A scripted plugin for the host tests."
        );
        assert_eq!(launcher.launches.load(Ordering::SeqCst), 0);

        // Add starts it and reports the same row plugins.list returns.
        let reply = server
            .handle(
                &call(
                    21,
                    "plugins.add",
                    json!({ "path": source.display().to_string(), "txn": txn }),
                ),
                super::Caller::Owner,
            )
            .await;
        assert_eq!(reply["result"]["isError"], false, "{reply}");
        let added: Value = serde_json::from_str(text_of(&reply)).expect("JSON");
        assert_eq!(added["tools"], 1);
        assert_eq!(added["plugin"]["namespace"], "hello");
        assert_eq!(added["plugin"]["state"], "running");

        let reply = server
            .handle(&call(22, "plugins.list", json!({})), super::Caller::Owner)
            .await;
        let listed: Value = serde_json::from_str(text_of(&reply)).expect("JSON");
        assert_eq!(listed[0]["namespace"], "hello");
        assert_eq!(listed[0]["tools"], 1);

        let reply = server
            .handle(
                &call(
                    23,
                    "plugins.logs",
                    json!({ "namespace": "hello", "lines": 10, "txn": txn }),
                ),
                super::Caller::Owner,
            )
            .await;
        let logged: Value = serde_json::from_str(text_of(&reply)).expect("JSON");
        assert_eq!(logged["namespace"], "hello");
        assert!(logged["lines"].is_array(), "{logged}");

        let reply = server
            .handle(
                &call(
                    24,
                    "plugins.remove",
                    json!({ "namespace": "hello", "txn": txn }),
                ),
                super::Caller::Owner,
            )
            .await;
        let removed: Value = serde_json::from_str(text_of(&reply)).expect("JSON");
        assert_eq!(removed["plugin"]["state"], "stopped");
        assert!(
            source.join("plugin.json").is_file(),
            "removal never deletes the operator's directory"
        );

        // A plugin error is the tool-text shape, not an MCP protocol error.
        let reply = server
            .handle(
                &call(
                    25,
                    "plugins.remove",
                    json!({ "namespace": "hello", "txn": txn }),
                ),
                super::Caller::Owner,
            )
            .await;
        assert_eq!(reply["result"]["isError"], true, "{reply}");
        let error: Value = serde_json::from_str(text_of(&reply)).expect("JSON");
        assert_eq!(error["code"], "PLUGIN_NOT_FOUND");
        assert_eq!(error["action"], "plugins.list");
    }

    #[tokio::test]
    async fn the_server_loads_the_plugin_registry_from_config_data() {
        let (_server, config, dir) = console_server("mcp-plugin-registry-load");
        let source = crate::plugins::test_support::plugin_dir(&dir, "hello");
        let manifest: Value = serde_json::from_str(
            &fs::read_to_string(source.join("plugin.json")).expect("the manifest"),
        )
        .expect("the manifest is JSON");
        fs::write(
            config.data.join("plugins.json"),
            json!({
                "version": 1,
                "plugins": [{
                    "manifest": manifest,
                    "path": source.display().to_string(),
                    "installed_at_ms": 0,
                }]
            })
            .to_string(),
        )
        .expect("the registry is written");

        let server = super::DeviceServer::new(&config, terminal::Limits::default());

        let listed = server.plugins.list().await;
        assert_eq!(listed.len(), 1, "the host read config.data/plugins.json");
        assert_eq!(listed[0].namespace, "hello");
        assert_eq!(
            listed[0].state,
            crate::plugins::host::PluginState::Stopped,
            "loading the registry starts nothing; start_all is the boot decision"
        );
        assert!(server.plugins.tools().is_empty());
        assert!(super::registry::tool("plugins.list").is_some());
    }

    // ---- the gate: a machine call needs a working transaction --------------------------------

    /// The audit row one call wrote, filtered by tool and half: a test must not mistake the
    /// harness's own `txn.begin` pair for the call it is about.
    fn audit_half<'a>(lines: &'a [Value], tool: &str, event: &str) -> &'a Value {
        if event == "end" {
            // An end line names no tool: it pairs with its begin by the audit's id.
            let begin = audit_half(lines, tool, "begin");
            return lines
                .iter()
                .find(|line| line["event"] == "end" && line["id"] == begin["id"])
                .unwrap_or_else(|| panic!("{tool}'s end line is in {lines:?}"));
        }
        lines
            .iter()
            .find(|line| line["tool"] == tool && line["event"] == event)
            .unwrap_or_else(|| panic!("{tool}'s {event} line is in {lines:?}"))
    }

    #[tokio::test]
    async fn a_machine_call_without_a_transaction_is_refused_and_told_the_fix() {
        let device = start("mcp-gate-required").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;

        let refused = client
            .call_raw("files.write", json!({ "path": "x", "content": "y" }))
            .await;

        assert_eq!(refused["result"]["isError"], true, "{refused}");
        let sentence = text_of(&refused);
        assert!(
            sentence.contains("this machine call needs a working transaction"),
            "the refusal says what is missing: {sentence:?}"
        );
        assert!(
            sentence.contains("txn.begin {session, purpose}")
                && sentence.contains("txn.begin {purpose}"),
            "the refusal names the fix for both scopes: {sentence:?}"
        );
        assert!(
            !device.config.files_root.join("x").exists(),
            "a refused call did not run"
        );

        let lines = audit_lines(&device);
        let begin = audit_half(&lines, "files.write", "begin");
        assert_eq!(begin["decision"], "deny", "{begin}");
        assert!(
            begin["txn"].is_null(),
            "a call with no transaction carries none: {begin}"
        );
        let end = lines
            .iter()
            .find(|line| line["event"] == "end" && line["id"] == begin["id"])
            .expect("the refusal has an end line");
        assert_eq!(end["error_kind"], "txn_required", "{end}");
    }

    #[tokio::test]
    async fn a_bootstrap_call_is_audited_with_no_transaction() {
        let device = start("mcp-gate-bootstrap").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;

        let created = client
            .call_raw("terminal.create", json!({ "kind": "pty" }))
            .await;
        assert_eq!(created["result"]["isError"], false, "{created}");

        let lines = audit_lines(&device);
        let begin = audit_half(&lines, "terminal.create", "begin");
        assert_eq!(begin["decision"], "allow", "{begin}");
        assert!(
            begin["txn"].is_null(),
            "creating the shell is what makes a transaction possible: {begin}"
        );
        assert_eq!(
            begin["bootstrap"], true,
            "the row says why it had no transaction: {begin}"
        );
        let end = lines
            .iter()
            .find(|line| line["event"] == "end" && line["id"] == begin["id"])
            .expect("the call has an end line");
        assert!(end["txn"].is_null(), "the end line names no txn: {end}");
    }

    #[tokio::test]
    async fn an_exempt_read_is_audited_with_no_transaction() {
        let device = start("mcp-gate-exempt").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;

        let listed = client.call_raw("terminal.list", json!({})).await;
        assert_eq!(listed["result"]["isError"], false, "{listed}");

        let lines = audit_lines(&device);
        let begin = audit_half(&lines, "terminal.list", "begin");
        assert!(begin["txn"].is_null(), "{begin}");
        assert_eq!(begin["decision"], "allow", "{begin}");
        assert!(
            begin.get("bootstrap").is_none(),
            "a read is exempt, not the call that makes a transaction possible: {begin}"
        );
    }

    #[tokio::test]
    async fn a_call_on_the_transactions_session_inherits_it() {
        let device = start("mcp-gate-inherit").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;
        let created = client
            .call_raw("terminal.create", json!({ "kind": "pty" }))
            .await;
        let id = json_of(&created)["id"]
            .as_str()
            .expect("a session id")
            .to_owned();

        let begun = client
            .call_raw(
                "txn.begin",
                json!({ "session": id, "purpose": "verify the suite" }),
            )
            .await;
        let txn = txn_id_of(&begun);

        let written = client
            .call_raw(
                "terminal.write",
                json!({ "id": id, "data": "echo inherited\n" }),
            )
            .await;
        assert_eq!(written["result"]["isError"], false, "{written}");

        let lines = audit_lines(&device);
        let end = audit_half(&lines, "terminal.write", "end");
        assert_eq!(
            end["txn"],
            json!(txn),
            "the call on the session rides the session's transaction: {end}"
        );
    }

    #[tokio::test]
    async fn a_call_naming_another_session_is_refused() {
        let device = start("mcp-gate-session-mismatch").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;
        let first = json_of(
            &client
                .call_raw("terminal.create", json!({ "kind": "pty" }))
                .await,
        )["id"]
            .as_str()
            .expect("a session id")
            .to_owned();
        let second = json_of(
            &client
                .call_raw("terminal.create", json!({ "kind": "pty" }))
                .await,
        )["id"]
            .as_str()
            .expect("a session id")
            .to_owned();
        let txn = txn_id_of(
            &client
                .call_raw(
                    "txn.begin",
                    json!({ "session": first, "purpose": "work on the first" }),
                )
                .await,
        );

        let refused = client
            .call_raw(
                "terminal.write",
                json!({ "id": second, "txn": txn, "data": "echo wrong\n" }),
            )
            .await;

        assert_eq!(refused["result"]["isError"], true, "{refused}");
        assert!(
            text_of(&refused).contains("another session"),
            "the refusal names the rule: {}",
            text_of(&refused)
        );
        let lines = audit_lines(&device);
        let end = audit_half(&lines, "terminal.write", "end");
        assert_eq!(end["error_kind"], "txn_session_mismatch", "{end}");
        assert_eq!(end["txn"], json!(txn), "the denial carries the txn: {end}");
    }

    /// **THE OPERATOR'S CONSOLE TRANSACTION IS THE MACHINE'S (round 27).** Only the three client
    /// credentials — a token, a grant, a mesh peer — are session-bound; the console's operator is the
    /// human at the machine's own page, so its session-less transaction still covers a call that
    /// names no session.
    #[tokio::test]
    async fn a_console_operators_session_less_call_rides_its_device_scope_transaction() {
        let (server, config, _dir) = console_server("mcp-gate-device-scope");
        let scopes = vec!["txn.begin".to_owned(), "files.write".to_owned()];
        let caller = super::Caller::Console {
            token_id: "operator",
            scopes: &scopes,
            allow_destructive: true,
            arrival: super::Arrival::Console,
            trace: None,
        };

        let begun = call_as(
            &server,
            caller,
            "txn.begin",
            json!({ "purpose": "write the machine's file" }),
        )
        .await;
        let txn = txn_id_of(&begun);

        let written = call_as(
            &server,
            caller,
            "files.write",
            json!({ "path": "machine.txt", "content": "written on the machine" }),
        )
        .await;

        assert_eq!(written["result"]["isError"], false, "{written}");
        assert_eq!(
            fs::read_to_string(config.files_root.join("machine.txt"))
                .expect("the write reached the files root"),
            "written on the machine"
        );
        let lines = audit_lines_of(&config);
        let end = audit_half(&lines, "files.write", "end");
        assert_eq!(
            end["txn"],
            json!(txn),
            "the machine call inherits the caller's device-scope transaction: {end}"
        );
    }

    /// **A CLIENT THAT RESOLVED NO TRANSACTION IS TOLD THE SESSION FIX (round 27).** The refusal is
    /// the gate's, so it precedes the capability: the file is not written, the audit's end row names
    /// the kind, and no transaction was invented to carry a call that has none.
    #[tokio::test]
    async fn a_clients_session_less_call_is_refused_with_the_session_fix() {
        let (server, config, _dir) = console_server("mcp-gate-client-session");
        let scopes = vec!["files.write".to_owned()];
        let caller = super::Caller::Console {
            token_id: "tok-client",
            scopes: &scopes,
            allow_destructive: true,
            arrival: super::Arrival::Console,
            trace: None,
        };

        let refused = call_as(
            &server,
            caller,
            "files.write",
            json!({ "path": "outside-a-session.txt", "content": "x" }),
        )
        .await;

        assert_eq!(refused["result"]["isError"], true, "{refused}");
        let sentence = text_of(&refused);
        assert!(
            sentence.starts_with("files.write: session_required: "),
            "the refusal is the gate's typed one: {sentence:?}"
        );
        for fix in ["terminal.create", "txn.begin {session, purpose}", "`txn`"] {
            assert!(
                sentence.contains(fix),
                "the refusal names the fix {fix:?}: {sentence:?}"
            );
        }
        assert!(
            !sentence.contains("txn.begin {purpose}"),
            "a client is not offered the machine's form: {sentence:?}"
        );
        assert!(
            !config.files_root.join("outside-a-session.txt").exists(),
            "a refused call did not run"
        );

        let lines = audit_lines_of(&config);
        let begin = audit_half(&lines, "files.write", "begin");
        assert_eq!(begin["decision"], "deny", "{begin}");
        assert!(
            begin["txn"].is_null(),
            "a client's session-less call carries no transaction: {begin}"
        );
        assert_eq!(
            audit_half(&lines, "files.write", "end")["error_kind"],
            "session_required",
            "the kind is the rule's name, not a missing transaction"
        );
    }

    /// **A CLIENT'S `txn.begin` WITHOUT A SESSION IS THE CAPABILITY'S OWN REFUSAL (round 27).** The
    /// gate does not see this call — `txn.begin` is exempt, or it could not open the record it opens
    /// — so the rule has to hold in the capability too: the registry refuses the begin and the tool
    /// answers the typed decline, naming the fix rather than a taken slot.
    #[tokio::test]
    async fn a_clients_begin_without_a_session_is_refused_session_required() {
        let (server, config, _dir) = console_server("mcp-client-begin-no-session");
        let scopes = vec!["txn.begin".to_owned()];
        let caller = super::Caller::Console {
            token_id: "tok-begins",
            scopes: &scopes,
            allow_destructive: true,
            arrival: super::Arrival::Console,
            trace: None,
        };

        let refused = call_as(
            &server,
            caller,
            "txn.begin",
            json!({ "purpose": "work with no session behind it" }),
        )
        .await;

        assert_eq!(refused["result"]["isError"], true, "{refused}");
        let sentence = text_of(&refused);
        assert!(
            sentence.starts_with("txn.begin: session_required: "),
            "the capability names the kind: {sentence:?}"
        );
        for fix in ["terminal.create", "txn.begin {session, purpose}"] {
            assert!(
                sentence.contains(fix),
                "the refusal names the fix {fix:?}: {sentence:?}"
            );
        }
        assert_eq!(
            server.txns().working_count(),
            0,
            "a refused begin mints nothing"
        );
        let lines = audit_lines_of(&config);
        let end = audit_half(&lines, "txn.begin", "end");
        assert_eq!(end["error_kind"], "session_required", "{end}");
        assert!(
            end["txn"].is_null(),
            "no record was minted to carry the refusal: {end}"
        );
    }

    /// **A CLIENT'S SESSION-BOUND TRANSACTION RIDES A TOOL THAT NAMES NO SESSION.** `files.write`
    /// has no `session` argument; the umbrella is the transaction's, so passing its id is the whole
    /// contract — and the receipt counts the write against that session's record.
    #[tokio::test]
    async fn a_clients_session_bound_txn_rides_a_tool_that_names_no_session() {
        let (server, config, _dir) = console_server("mcp-gate-client-session-txn");
        let scopes = vec![
            "terminal.create".to_owned(),
            "txn.begin".to_owned(),
            "txn.commit".to_owned(),
            "files.write".to_owned(),
        ];
        let caller = super::Caller::Console {
            token_id: "tok-session",
            scopes: &scopes,
            allow_destructive: true,
            arrival: super::Arrival::Console,
            trace: None,
        };

        let created = call_as(&server, caller, "terminal.create", json!({ "kind": "pty" })).await;
        assert_eq!(created["result"]["isError"], false, "{created}");
        let session = json_of(&created)["id"]
            .as_str()
            .expect("a session id")
            .to_owned();
        let txn = txn_id_of(
            &call_as(
                &server,
                caller,
                "txn.begin",
                json!({ "session": session, "purpose": "write inside the session" }),
            )
            .await,
        );

        let written = call_as(
            &server,
            caller,
            "files.write",
            json!({
                "path": "in-session.txt",
                "content": "kept in the session",
                "txn": txn
            }),
        )
        .await;

        assert_eq!(written["result"]["isError"], false, "{written}");
        assert_eq!(
            fs::read_to_string(config.files_root.join("in-session.txt"))
                .expect("the write reached the files root"),
            "kept in the session"
        );
        let lines = audit_lines_of(&config);
        let end = audit_half(&lines, "files.write", "end");
        assert_eq!(end["txn"], json!(txn), "the write rides the session: {end}");

        let receipt = json_of(&call_as(&server, caller, "txn.commit", json!({ "txn": txn })).await);
        assert_eq!(
            receipt["observed"]["calls"], 1,
            "the write is counted against its transaction: {receipt}"
        );
        assert_eq!(receipt["session"], json!(session), "{receipt}");
    }

    /// **A CLIENT MAY NOT RIDE A DEVICE-SCOPE RECORD, EVEN A WORKING ONE.** The id exists and the
    /// record is open — the refusal is about whose record it is, not whether it exists.
    #[tokio::test]
    async fn a_client_cannot_ride_a_device_scope_transaction() {
        let (server, config, _dir) = console_server("mcp-gate-client-device-txn");
        let machine = fixture_txn(&server);
        assert!(
            server
                .txns()
                .get(&summrise_core::TxnId::new(&machine))
                .is_some_and(|txn| txn.is_working() && txn.is_device_scope()),
            "the fixture left a working device-scope record"
        );
        let scopes = vec!["files.write".to_owned()];
        let caller = super::Caller::Console {
            token_id: "tok-rides-machine",
            scopes: &scopes,
            allow_destructive: true,
            arrival: super::Arrival::Console,
            trace: None,
        };

        let refused = call_as(
            &server,
            caller,
            "files.write",
            json!({ "path": "ridden.txt", "content": "x", "txn": machine }),
        )
        .await;

        assert_eq!(refused["result"]["isError"], true, "{refused}");
        assert!(
            text_of(&refused).contains("session_required"),
            "the refusal is the session rule, not an unknown id: {}",
            text_of(&refused)
        );
        assert!(
            !config.files_root.join("ridden.txt").exists(),
            "a refused call did not run"
        );
        let lines = audit_lines_of(&config);
        let end = audit_half(&lines, "files.write", "end");
        assert_eq!(end["error_kind"], "session_required", "{end}");
        assert_eq!(
            end["txn"],
            json!(machine),
            "the refusal still names the record the call resolved: {end}"
        );
    }

    /// **THE MACHINE'S OWN DOORS KEEP DEVICE-SCOPE.** The console's operator inherits its
    /// transaction; the install door has no slot to inherit from, so it names its record on the
    /// call — the same contract the direct `/mcp` client follows.
    #[tokio::test]
    async fn the_console_operator_and_the_install_door_keep_device_scope() {
        let (server, config, _dir) = console_server("mcp-gate-machine-doors");
        let owner = super::Caller::Owner;
        let install_txn = txn_id_of(
            &call_as(
                &server,
                owner,
                "txn.begin",
                json!({ "purpose": "the owner's machine work" }),
            )
            .await,
        );
        let wrote = call_as(
            &server,
            owner,
            "files.write",
            json!({
                "path": "owner.txt",
                "content": "written by the owner",
                "txn": install_txn
            }),
        )
        .await;
        assert_eq!(wrote["result"]["isError"], false, "{wrote}");

        let scopes = vec!["txn.begin".to_owned(), "files.write".to_owned()];
        let operator = super::Caller::Console {
            token_id: "operator",
            scopes: &scopes,
            allow_destructive: true,
            arrival: super::Arrival::Console,
            trace: None,
        };
        let operator_txn = txn_id_of(
            &call_as(
                &server,
                operator,
                "txn.begin",
                json!({ "purpose": "your console on this machine" }),
            )
            .await,
        );
        let wrote = call_as(
            &server,
            operator,
            "files.write",
            json!({ "path": "operator.txt", "content": "written by the operator" }),
        )
        .await;
        assert_eq!(wrote["result"]["isError"], false, "{wrote}");

        assert_eq!(
            fs::read_to_string(config.files_root.join("owner.txt")).expect("the owner's file"),
            "written by the owner"
        );
        assert_eq!(
            fs::read_to_string(config.files_root.join("operator.txt"))
                .expect("the operator's file"),
            "written by the operator"
        );
        let lines = audit_lines_of(&config);
        let written: Vec<&Value> = lines
            .iter()
            .filter(|line| line["event"] == "begin" && line["tool"] == "files.write")
            .collect();
        assert_eq!(written.len(), 2, "{lines:?}");
        assert_eq!(written[0]["txn"], json!(install_txn), "{lines:?}");
        assert_eq!(
            written[1]["txn"],
            json!(operator_txn),
            "the operator's call inherits its device-scope transaction: {lines:?}"
        );
    }

    #[tokio::test]
    async fn a_session_less_call_without_any_transaction_is_refused_and_told_the_fix() {
        let device = start("mcp-gate-device-required").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;

        let refused = client
            .call_raw("memory.append", json!({ "text": "no transaction" }))
            .await;

        assert_eq!(refused["result"]["isError"], true, "{refused}");
        let sentence = text_of(&refused);
        for form in ["txn.begin {session, purpose}", "txn.begin {purpose}"] {
            assert!(
                sentence.contains(form),
                "the fix names {form:?}: {sentence}"
            );
        }
    }

    #[tokio::test]
    async fn a_call_under_an_unknown_transaction_is_refused() {
        let device = start("mcp-gate-unknown").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;

        let refused = client
            .call_raw(
                "files.write",
                json!({ "path": "unknown.txt", "content": "x", "txn": "txn-999" }),
            )
            .await;

        assert_eq!(refused["result"]["isError"], true, "{refused}");
        assert!(
            text_of(&refused).contains("no transaction with that id"),
            "the refusal says the id is unknown: {}",
            text_of(&refused)
        );
        assert!(
            !device.config.files_root.join("unknown.txt").exists(),
            "a call refused for its transaction did not run"
        );
        let lines = audit_lines(&device);
        let end = audit_half(&lines, "files.write", "end");
        assert_eq!(end["error_kind"], "txn_unknown", "{end}");
        assert_eq!(
            end["txn"],
            json!("txn-999"),
            "the denial carries the id the caller named: {end}"
        );
    }

    #[tokio::test]
    async fn a_txn_argument_that_is_not_an_id_is_refused() {
        let device = start("mcp-gate-malformed-txn").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;

        let refused = client
            .call_raw(
                "files.write",
                json!({ "path": "malformed.txt", "content": "x", "txn": 42 }),
            )
            .await;

        assert_eq!(refused["result"]["isError"], true, "{refused}");
        assert!(
            text_of(&refused).contains("must be a transaction id string"),
            "the refusal names the shape: {}",
            text_of(&refused)
        );
        let lines = audit_lines(&device);
        let begin = audit_half(&lines, "files.write", "begin");
        assert_eq!(begin["decision"], "deny", "{begin}");
        assert!(
            begin["txn"].is_null(),
            "a value that is not an id resolves no transaction: {begin}"
        );
        let end = audit_half(&lines, "files.write", "end");
        assert_eq!(end["error_kind"], "txn_unknown", "{end}");
    }

    /// **A SESSION'S CALL TAKES ONLY THAT SESSION'S TRANSACTION (the install door here).** Passing a
    /// device-scope record to a tool that names a session is `txn_scope_mismatch` for the machine's
    /// own door — the shapes disagree. (A *client* never gets this far with a device-scope record:
    /// `session_required` refuses it earlier, in `admit_txn`, and round 27's client tests pin that.)
    #[tokio::test]
    async fn a_session_scoped_call_cannot_use_a_device_scope_transaction() {
        let device = start("mcp-gate-scope-session").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;
        let id = json_of(
            &client
                .call_raw("terminal.create", json!({ "kind": "pty" }))
                .await,
        )["id"]
            .as_str()
            .expect("a session id")
            .to_owned();
        let machine = txn_id_of(
            &client
                .call_raw("txn.begin", json!({ "purpose": "work on the machine" }))
                .await,
        );

        let refused = client
            .call_raw(
                "terminal.write",
                json!({ "id": id, "txn": machine, "data": "echo scope\n" }),
            )
            .await;

        assert_eq!(refused["result"]["isError"], true, "{refused}");
        let lines = audit_lines(&device);
        let end = audit_half(&lines, "terminal.write", "end");
        assert_eq!(end["error_kind"], "txn_scope_mismatch", "{end}");
        assert_eq!(end["txn"], json!(machine), "{end}");
    }

    /// **THE SHAPES STILL DISAGREE FOR THE MACHINE'S OWN DOOR.** A session-bound record passed to a
    /// tool that names no session is `txn_scope_mismatch` when the install door sends it. Round 27
    /// makes that same pairing the **lawful** client path (`a_clients_session_bound_txn_rides_a_tool
    /// _that_names_no_session`): the session is the umbrella, and a client's work is session-bound.
    #[tokio::test]
    async fn a_device_scope_call_cannot_use_a_session_transaction() {
        let device = start("mcp-gate-scope-machine").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;
        let id = json_of(
            &client
                .call_raw("terminal.create", json!({ "kind": "pty" }))
                .await,
        )["id"]
            .as_str()
            .expect("a session id")
            .to_owned();
        let session_txn = txn_id_of(
            &client
                .call_raw(
                    "txn.begin",
                    json!({ "session": id, "purpose": "work on the session" }),
                )
                .await,
        );

        let refused = client
            .call_raw(
                "files.write",
                json!({ "path": "wrong.txt", "content": "x", "txn": session_txn }),
            )
            .await;

        assert_eq!(refused["result"]["isError"], true, "{refused}");
        let lines = audit_lines(&device);
        let end = audit_half(&lines, "files.write", "end");
        assert_eq!(end["error_kind"], "txn_scope_mismatch", "{end}");
        assert_eq!(end["txn"], json!(session_txn), "{end}");
    }

    #[tokio::test]
    async fn a_second_begin_on_the_same_session_is_refused() {
        let device = start("mcp-gate-second-begin").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;
        let id = json_of(
            &client
                .call_raw("terminal.create", json!({ "kind": "pty" }))
                .await,
        )["id"]
            .as_str()
            .expect("a session id")
            .to_owned();
        let first = txn_id_of(
            &client
                .call_raw(
                    "txn.begin",
                    json!({ "session": id, "purpose": "the first attempt" }),
                )
                .await,
        );

        let second = client
            .call_raw(
                "txn.begin",
                json!({ "session": id, "purpose": "the second attempt" }),
            )
            .await;

        assert_eq!(second["result"]["isError"], true, "{second}");
        assert!(
            text_of(&second).contains("already open"),
            "the refusal says one is open: {}",
            text_of(&second)
        );
        let lines = audit_lines(&device);
        let begins: Vec<&Value> = lines
            .iter()
            .filter(|line| line["tool"] == "txn.begin" && line["event"] == "begin")
            .collect();
        assert_eq!(begins.len(), 2, "two begins were attempted: {lines:?}");
        let second_end = lines
            .iter()
            .find(|line| line["event"] == "end" && line["id"] == begins[1]["id"])
            .expect("the second begin has an end line");
        assert_eq!(
            second_end["error_kind"],
            json!("txn_already_open"),
            "the second begin is a typed refusal: {lines:?}"
        );
        assert_eq!(
            lines
                .iter()
                .filter(|line| line["event"] == "end" && line["outcome"] == "started")
                .count(),
            1,
            "one begin started a record: {lines:?}"
        );
        assert!(!first.is_empty());
    }

    #[tokio::test]
    async fn a_call_under_an_ended_transaction_is_refused() {
        let device = start("mcp-gate-ended").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;
        let id = json_of(
            &client
                .call_raw("terminal.create", json!({ "kind": "pty" }))
                .await,
        )["id"]
            .as_str()
            .expect("a session id")
            .to_owned();
        let txn = txn_id_of(
            &client
                .call_raw(
                    "txn.begin",
                    json!({ "session": id, "purpose": "a finished unit" }),
                )
                .await,
        );
        let committed = client.call_raw("txn.commit", json!({ "txn": txn })).await;
        assert_eq!(committed["result"]["isError"], false, "{committed}");

        let refused = client
            .call_raw(
                "terminal.write",
                json!({ "id": id, "txn": txn, "data": "echo late\n" }),
            )
            .await;

        assert_eq!(refused["result"]["isError"], true, "{refused}");
        assert!(
            text_of(&refused).contains("has ended"),
            "the refusal says it ended: {}",
            text_of(&refused)
        );
        let lines = audit_lines(&device);
        let end = audit_half(&lines, "terminal.write", "end");
        assert_eq!(end["error_kind"], "txn_ended", "{end}");
        assert_eq!(
            end["txn"],
            json!(txn),
            "the denial carries the ended id: {end}"
        );
    }

    #[tokio::test]
    async fn the_receipt_puts_declaration_beside_observation() {
        let device = start("mcp-gate-receipt").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;
        let id = json_of(
            &client
                .call_raw("terminal.create", json!({ "kind": "pty" }))
                .await,
        )["id"]
            .as_str()
            .expect("a session id")
            .to_owned();
        let other = json_of(
            &client
                .call_raw("terminal.create", json!({ "kind": "pty" }))
                .await,
        )["id"]
            .as_str()
            .expect("a session id")
            .to_owned();
        let txn = txn_id_of(
            &client
                .call_raw(
                    "txn.begin",
                    json!({ "session": id, "purpose": "two writes and a refusal" }),
                )
                .await,
        );

        for data in ["echo one\n", "echo two\n"] {
            let written = client
                .call_raw(
                    "terminal.write",
                    json!({ "id": id, "txn": txn, "data": data }),
                )
                .await;
            assert_eq!(written["result"]["isError"], false, "{written}");
        }
        // A denied call with the txn resolved still counts as a refusal of it: the transaction is
        // named, but it belongs to the other session.
        let denied = client
            .call_raw(
                "terminal.write",
                json!({ "id": other, "txn": txn, "data": "not counted as a call\n" }),
            )
            .await;
        assert_eq!(denied["result"]["isError"], true, "{denied}");

        let receipt = json_of(&client.call_raw("txn.commit", json!({ "txn": txn })).await);

        assert_eq!(receipt["txn"], json!(txn), "{receipt}");
        assert_eq!(receipt["state"], "committed", "{receipt}");
        assert_eq!(receipt["session"], json!(id), "{receipt}");
        assert_eq!(receipt["purpose"], "two writes and a refusal", "{receipt}");
        assert_eq!(receipt["by"]["kind"], "install", "{receipt}");
        assert_eq!(
            receipt["observed"]["calls"], 2,
            "only the admitted calls count: {receipt}"
        );
        assert_eq!(receipt["observed"]["failures"], 0, "{receipt}");
        assert_eq!(
            receipt["observed"]["refusals"], 1,
            "the denied call is counted against its transaction: {receipt}"
        );
        assert!(
            receipt["observed"]["duration_ms"].as_u64().is_some(),
            "the receipt names how long it ran: {receipt}"
        );
        assert!(
            receipt["started_at_ms"].as_i64().is_some()
                && receipt["ended_at_ms"].as_i64().is_some(),
            "the receipt names both ends: {receipt}"
        );
    }

    #[tokio::test]
    async fn a_denied_call_still_counts_against_its_transaction() {
        let (server, config, _dir) = console_server("mcp-gate-denied-counts");
        let scopes = vec!["txn.begin".to_owned(), "txn.commit".to_owned()];
        let caller = super::Caller::Console {
            token_id: "tok-denied",
            scopes: &scopes,
            allow_destructive: true,
            arrival: super::Arrival::Console,
            trace: None,
        };
        // The token is a client credential, so its transaction is session-bound (round 27). The
        // session is created directly on the registry: this test is about the denial, and the
        // create's own audit pair would be noise.
        let session = server
            .terminal_registry()
            .create(
                summrise_core::Holder {
                    kind: summrise_core::HolderKind::Token,
                    token_id: Some("tok-denied".to_owned()),
                },
                None,
                terminal::CreateTarget::Pty { shell: None },
                24,
                80,
            )
            .await
            .expect("the token's session");
        let txn = txn_id_of(
            &call_as(
                &server,
                caller,
                "txn.begin",
                json!({ "session": session.as_str(), "purpose": "a scope this token does not have" }),
            )
            .await,
        );

        // Authorize refuses the call (the token does not cover files.write) before dispatch. The
        // gate resolved the transaction the call names first, so the denial carries it and counts
        // — a client's session transaction is passed on calls that name no session (round 27).
        let denied = call_as(
            &server,
            caller,
            "files.write",
            json!({ "path": "denied.txt", "content": "x", "txn": txn }),
        )
        .await;
        assert!(denied.get("error").is_some(), "{denied}");
        let lines = audit_lines_of(&config);
        let end = audit_half(&lines, "files.write", "end");
        assert_eq!(end["error_kind"], "denied", "{end}");
        assert_eq!(end["txn"], json!(txn), "the denial carries the txn: {end}");

        let receipt = json_of(&call_as(&server, caller, "txn.commit", json!({ "txn": txn })).await);
        assert_eq!(
            receipt["observed"]["refusals"], 1,
            "a denied call is not lost from the receipt: {receipt}"
        );
        assert_eq!(receipt["observed"]["calls"], 0, "{receipt}");
    }

    #[tokio::test]
    async fn an_old_shaped_token_begins_works_and_commits() {
        let (server, config, _dir) = console_server("mcp-old-token-control-plane");
        // The record predates `txn.*`: the list names the session it creates and the write it
        // makes, never the control plane. A client's work is session-bound (round 27), so the
        // session comes first; the begin still needs no `txn.begin` row in the list.
        let scopes = vec!["terminal.create".to_owned(), "files.write".to_owned()];
        let caller = super::Caller::Console {
            token_id: "tok-old",
            scopes: &scopes,
            allow_destructive: true,
            arrival: super::Arrival::Console,
            trace: None,
        };
        let created = call_as(&server, caller, "terminal.create", json!({ "kind": "pty" })).await;
        assert_eq!(created["result"]["isError"], false, "{created}");
        let session = json_of(&created)["id"]
            .as_str()
            .expect("a session id")
            .to_owned();
        let txn = txn_id_of(
            &call_as(
                &server,
                caller,
                "txn.begin",
                json!({ "session": session, "purpose": "an old token still groups work" }),
            )
            .await,
        );
        let wrote = call_as(
            &server,
            caller,
            "files.write",
            json!({ "path": "old.txt", "content": "ok", "txn": txn }),
        )
        .await;
        assert_eq!(wrote["result"]["isError"], false, "{wrote}");
        let receipt = json_of(&call_as(&server, caller, "txn.commit", json!({ "txn": txn })).await);
        assert_eq!(receipt["state"], "committed", "{receipt}");
        assert_eq!(
            receipt["observed"]["calls"], 1,
            "the call is in the receipt: {receipt}"
        );
        let lines = audit_lines_of(&config);
        assert_eq!(
            audit_half(&lines, "files.write", "begin")["txn"],
            json!(txn)
        );
    }

    /// **A NARROW TOKEN IS REFUSED BY ITS SCOPE, NOT BY THE SESSION RULE (round 27).** The token
    /// names the session it works in and the one tool it reads; the write it never named is the
    /// authorization's refusal (`denied`), which is a different answer from `session_required` and
    /// must stay one.
    #[tokio::test]
    async fn a_token_narrowed_to_one_tool_begins_a_transaction_and_nothing_else() {
        let (server, _config, _dir) = console_server("mcp-narrow-token");
        let scopes = vec![
            "terminal.create".to_owned(),
            "txn.begin".to_owned(),
            "files.read".to_owned(),
        ];
        let caller = super::Caller::Console {
            token_id: "tok-narrow",
            scopes: &scopes,
            allow_destructive: true,
            arrival: super::Arrival::Console,
            trace: None,
        };
        let created = call_as(&server, caller, "terminal.create", json!({ "kind": "pty" })).await;
        let session = json_of(&created)["id"]
            .as_str()
            .expect("a session id")
            .to_owned();
        let txn = txn_id_of(
            &call_as(
                &server,
                caller,
                "txn.begin",
                json!({ "session": session, "purpose": "narrow" }),
            )
            .await,
        );
        for (name, args) in [
            ("files.write", json!({"path":"no","content":"x","txn": txn})),
            ("host.facts", json!({})),
        ] {
            let refused = call_as(&server, caller, name, args).await;
            assert!(
                refused.get("error").is_some() || refused["result"]["isError"] == true,
                "{name}: {refused}"
            );
        }
        // The write is outside the token's scope, so the refusal is the authorization's, not the
        // session rule's: the token did bring a session-bound transaction with it.
        let write = call_as(
            &server,
            caller,
            "files.write",
            json!({ "path": "no", "content": "x", "txn": txn }),
        )
        .await;
        let sentence = write["error"]["message"]
            .as_str()
            .or_else(|| write["result"]["content"][0]["text"].as_str())
            .unwrap_or_default();
        assert!(
            sentence.contains("does not cover"),
            "the refusal is the scope's: {sentence}"
        );
        assert!(
            !sentence.contains("session_required"),
            "a scoped refusal is not a session refusal: {sentence}"
        );
        let receipt = json_of(&call_as(&server, caller, "txn.commit", json!({ "txn": txn })).await);
        assert!(
            receipt["observed"]["refusals"].as_u64().unwrap_or(0) >= 1,
            "a refused call is not lost from the receipt: {receipt}"
        );
    }

    /// **THE CONTROL PLANE IS OPEN TO EVERY DOOR, AND A CLIENT'S BEGIN IS STILL SESSION-BOUND
    /// (round 27).** A credential minted before `txn.*` existed never named `txn.begin`, so the
    /// allowlist checkpoints still admit the three control-plane verbs — but the session rule is a
    /// rule about the work, not a name in a list: a token, a grant and a mesh peer begin inside a
    /// session, and the install door and the console's operator may still begin on the machine.
    #[tokio::test]
    async fn every_door_begins_a_transaction_from_a_credential_that_predates_it() {
        let (server, _config, _dir) = console_server("mcp-every-door-control-plane");
        // The credential a door hands the device, with the one name that would have made the
        // control plane reachable on its own dropped: `txn.begin` is not in this list.
        let tools = vec![
            "terminal.create".to_owned(),
            "terminal.list".to_owned(),
            "terminal.close".to_owned(),
        ];
        let grant = summrise_core::grant::Grant {
            device_id: "ab".repeat(32),
            tools: tools.clone(),
            expires_at_ms: (crate::http::now_ms() + 60_000) as u64,
            allow_destructive: true,
            nonce: String::new(),
            grant_epoch: 0,
        };
        let console = super::Caller::Console {
            token_id: "operator",
            scopes: &tools,
            allow_destructive: true,
            arrival: super::Arrival::Console,
            trace: None,
        };
        let token = super::Caller::Console {
            token_id: "tok-bound",
            scopes: &tools,
            allow_destructive: true,
            arrival: super::Arrival::Console,
            trace: None,
        };
        let grant_door = super::Caller::Granted {
            grant: &grant,
            arrival: super::Arrival::Console,
            peer: None,
            trace: None,
        };
        let mesh = super::Caller::Granted {
            grant: &grant,
            arrival: super::Arrival::Mesh,
            peer: None,
            trace: None,
        };
        let doors: [(&str, super::Caller<'_>); 5] = [
            ("install", super::Caller::Owner),
            ("console", console),
            ("token", token),
            ("grant", grant_door),
            ("mesh", mesh),
        ];
        for (door, caller) in doors {
            // A `Required` machine call needs the credential to cover it too: `terminal.create`
            // opens the session a client's transaction is begun inside.
            let created =
                call_as(&server, caller, "terminal.create", json!({ "kind": "pty" })).await;
            assert_eq!(created["result"]["isError"], false, "{door}: {created}");
            let session = json_of(&created)["id"]
                .as_str()
                .expect("a session id")
                .to_owned();
            let begun = if door == "install" || door == "console" {
                call_as(
                    &server,
                    caller,
                    "txn.begin",
                    json!({ "purpose": "a credential that predates the gate" }),
                )
                .await
            } else {
                call_as(
                    &server,
                    caller,
                    "txn.begin",
                    json!({ "session": session, "purpose": "a credential that predates the gate" }),
                )
                .await
            };
            let txn = txn_id_of(&begun);
            assert!(!txn.is_empty(), "{door}: the begin answers an id");
            let receipt =
                json_of(&call_as(&server, caller, "txn.commit", json!({ "txn": txn })).await);
            assert_eq!(receipt["txn"], json!(txn), "{door}: {receipt}");
            assert_eq!(receipt["state"], "committed", "{door}: {receipt}");
            // The begin and the commit are the record's own exempt calls, and this test ran no
            // work between them, so the receipt observes no counted call.
            assert_eq!(receipt["observed"]["calls"], 0, "{door}: {receipt}");
        }
    }

    #[tokio::test]
    async fn an_abort_reverts_nothing_and_records_its_reason() {
        let device = start("mcp-gate-abort").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;
        let id = json_of(
            &client
                .call_raw("terminal.create", json!({ "kind": "pty" }))
                .await,
        )["id"]
            .as_str()
            .expect("a session id")
            .to_owned();
        let txn = txn_id_of(
            &client
                .call_raw(
                    "txn.begin",
                    json!({ "session": id, "purpose": "an attempt" }),
                )
                .await,
        );
        let written = client
            .call_raw(
                "terminal.write",
                json!({ "id": id, "txn": txn, "data": "echo not undone\n" }),
            )
            .await;
        assert_eq!(written["result"]["isError"], false, "{written}");

        let receipt = json_of(
            &client
                .call_raw(
                    "txn.abort",
                    json!({ "txn": txn, "reason": "the build was red" }),
                )
                .await,
        );

        assert_eq!(receipt["state"], "aborted", "{receipt}");
        assert_eq!(receipt["reason"], "the build was red", "{receipt}");
        assert_eq!(
            receipt["observed"]["calls"], 1,
            "an abort reverts nothing: the call stays observed: {receipt}"
        );
        // The session is still live, and the write's effect is still there.
        let listed = json_of(&client.call_raw("terminal.list", json!({})).await);
        assert_eq!(listed[0]["id"], json!(id), "{listed}");

        let refused = client
            .call_raw(
                "terminal.write",
                json!({ "id": id, "txn": txn, "data": "echo after\n" }),
            )
            .await;
        assert_eq!(refused["result"]["isError"], true, "{refused}");
        let lines = audit_lines(&device);
        let commit_end = audit_half(&lines, "txn.abort", "end");
        assert_eq!(commit_end["outcome"], "aborted", "{commit_end}");
    }

    #[tokio::test]
    async fn a_begin_with_a_goal_writes_the_session_goal_and_snapshots_it() {
        let device = start("mcp-gate-begin-goal").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;
        let id = json_of(
            &client
                .call_raw("terminal.create", json!({ "kind": "pty" }))
                .await,
        )["id"]
            .as_str()
            .expect("a session id")
            .to_owned();

        let begun = json_of(
            &client
                .call_raw(
                    "txn.begin",
                    json!({
                        "session": id,
                        "purpose": "ship the spine",
                        "goal": "ship the spine this week",
                    }),
                )
                .await,
        );
        let txn = begun["txn"].as_str().expect("a txn id").to_owned();
        assert_eq!(
            begun["goal_at_start"]["text"], "ship the spine this week",
            "the begin snapshots the goal it just wrote: {begun}"
        );
        let listed = json_of(&client.call_raw("terminal.list", json!({})).await);
        assert_eq!(
            listed[0]["goal"]["text"], "ship the spine this week",
            "a session-bound begin writes the session's goal: {listed}"
        );

        // The goal did not change, so the receipt does not name one at the end.
        let receipt = json_of(&client.call_raw("txn.commit", json!({ "txn": txn })).await);
        assert_eq!(
            receipt["goal_at_start"]["text"], "ship the spine this week",
            "{receipt}"
        );
        assert!(
            receipt.get("goal_at_end").is_none(),
            "an unchanged goal is not restated: {receipt}"
        );

        // It changed: the receipt names the new goal.
        let txn = txn_id_of(
            &client
                .call_raw("txn.begin", json!({ "session": id, "purpose": "rewrite" }))
                .await,
        );
        let set = client
            .call_raw(
                "terminal.goal",
                json!({ "id": id, "action": "set", "goal": "rewrite the parser" }),
            )
            .await;
        assert_eq!(set["result"]["isError"], false, "{set}");
        let receipt = json_of(&client.call_raw("txn.commit", json!({ "txn": txn })).await);
        assert_eq!(
            receipt["goal_at_end"]["text"], "rewrite the parser",
            "a changed goal is named at the end: {receipt}"
        );

        // It was cleared: the ending names the absence rather than omitting the field.
        let txn = txn_id_of(
            &client
                .call_raw("txn.begin", json!({ "session": id, "purpose": "clear it" }))
                .await,
        );
        let cleared = client
            .call_raw("terminal.goal", json!({ "id": id, "action": "clear" }))
            .await;
        assert_eq!(cleared["result"]["isError"], false, "{cleared}");
        let receipt = json_of(&client.call_raw("txn.commit", json!({ "txn": txn })).await);
        assert!(
            receipt.get("goal_at_end").is_some(),
            "a cleared goal differs, so the field is present: {receipt}"
        );
        assert!(
            receipt["goal_at_end"].is_null(),
            "the cleared goal is an explicit absence: {receipt}"
        );
    }

    #[tokio::test]
    async fn a_close_aborts_the_transaction_and_preserves_its_start_goal() {
        let (server, _config, _dir) = console_server("mcp-gate-close-abort");
        server
            .terminal
            .attach_txn_cleanup(Arc::clone(&server.txns), Arc::clone(&server.audit));
        let created = call_as(
            &server,
            super::Caller::Owner,
            "terminal.create",
            json!({ "kind": "pty" }),
        )
        .await;
        let id = json_of(&created)["id"]
            .as_str()
            .expect("a session id")
            .to_owned();
        let begun = call_as(
            &server,
            super::Caller::Owner,
            "txn.begin",
            json!({
                "session": id,
                "purpose": "work that outlives its shell",
                "goal": "the umbrella stays",
            }),
        )
        .await;
        let txn = txn_id_of(&begun);
        let closed = call_as(
            &server,
            super::Caller::Owner,
            "terminal.close",
            json!({ "id": id, "txn": txn }),
        )
        .await;
        assert_eq!(closed["result"]["isError"], false, "{closed}");
        let closed = json_of(&closed);
        assert_eq!(closed["txn_aborted"], txn);

        // The session is gone, so there is no goal to read — but that is not a clear. The aborted
        // record keeps the snapshot the begin took and does not claim the umbrella changed.
        let record = server
            .txns()
            .get(&summrise_core::TxnId::new(&txn))
            .expect("the aborted record is retained");
        assert_eq!(record.state(), TxnState::Aborted);
        assert_eq!(record.reason(), Some("the terminal session closed"));
        assert_eq!(
            record.goal_at_start().map(|goal| goal.text()),
            Some("the umbrella stays"),
            "the aborted record keeps its start snapshot"
        );

        let committed = call_as(
            &server,
            super::Caller::Owner,
            "txn.commit",
            json!({ "txn": txn }),
        )
        .await;
        assert_eq!(committed["result"]["isError"], true, "{committed}");
        assert!(
            text_of(&committed).contains("txn_ended"),
            "an already aborted record cannot be committed: {committed}"
        );
    }

    #[tokio::test]
    async fn the_audit_row_carries_the_purpose_and_the_state_so_an_orphan_group_survives() {
        let device = start("mcp-gate-orphan").await;
        let mut client = Client::authorized(&device);
        client.initialize().await;
        let id = json_of(
            &client
                .call_raw("terminal.create", json!({ "kind": "pty" }))
                .await,
        )["id"]
            .as_str()
            .expect("a session id")
            .to_owned();
        let purpose = "leave a header the orphan group can read";
        let txn = txn_id_of(
            &client
                .call_raw("txn.begin", json!({ "session": id, "purpose": purpose }))
                .await,
        );
        let _ = client.call_raw("txn.commit", json!({ "txn": txn })).await;

        let lines = audit_lines(&device);
        let begin = lines
            .iter()
            .find(|line| line["tool"] == "txn.begin" && line["event"] == "begin")
            .expect("the begin row");
        let begin_end = lines
            .iter()
            .find(|line| line["event"] == "end" && line["id"] == begin["id"])
            .expect("the begin row's end");
        assert_eq!(
            begin["args"],
            json!(format!("purpose={purpose}")),
            "the purpose is on the row, so a group can name itself after a restart: {begin}"
        );
        assert_eq!(
            begin_end["txn"],
            json!(txn),
            "the begin's end line carries the id it minted: {begin_end}"
        );
        assert_eq!(begin_end["outcome"], "started", "{begin_end}");

        let commit_begin = lines
            .iter()
            .find(|line| line["tool"] == "txn.commit" && line["event"] == "begin")
            .expect("the commit row");
        assert_eq!(
            commit_begin["txn"],
            json!(txn),
            "the commit row is grouped under the transaction it ended: {commit_begin}"
        );
        let commit_end = lines
            .iter()
            .find(|line| line["event"] == "end" && line["id"] == commit_begin["id"])
            .expect("the commit row's end");
        assert_eq!(
            commit_end["outcome"], "committed",
            "the declaration's end is on the row: {commit_end}"
        );
        assert_eq!(commit_end["txn"], json!(txn), "{commit_end}");
    }

    #[tokio::test]
    async fn a_goal_refused_for_the_wrong_writer_is_a_typed_decline() {
        let (server, config, bus, _dir) = journaled_server("mcp-gate-goal-writer");
        let creator_scopes = vec!["terminal.create".to_owned()];
        let creator = super::Caller::Console {
            token_id: "tok-creator",
            scopes: &creator_scopes,
            allow_destructive: true,
            arrival: super::Arrival::Console,
            trace: None,
        };
        let created = call_as(
            &server,
            creator,
            "terminal.create",
            json!({ "kind": "pty" }),
        )
        .await;
        let id = json_of(&created)["id"]
            .as_str()
            .expect("a session id")
            .to_owned();

        let writer_scopes = vec!["terminal.goal".to_owned()];
        let writer = super::Caller::Console {
            token_id: "tok-writer",
            scopes: &writer_scopes,
            allow_destructive: true,
            arrival: super::Arrival::Console,
            trace: None,
        };
        let refused = call_as(
            &server,
            writer,
            "terminal.goal",
            json!({ "id": id, "action": "set", "goal": "not mine" }),
        )
        .await;

        assert_eq!(refused["result"]["isError"], true, "{refused}");
        assert!(
            text_of(&refused).contains("written only by the holder that created it"),
            "the refusal says why: {}",
            text_of(&refused)
        );
        let lines = audit_lines_of(&config);
        let end = audit_half(&lines, "terminal.goal", "end");
        assert_eq!(
            end["error_kind"], "not_goal_writer",
            "the refusal keeps its own kind on the row: {end}"
        );
        let denials: Vec<_> = journal_of(&bus)
            .into_iter()
            .filter(|event| event.kind == "call.denied")
            .collect();
        assert_eq!(
            denials.len(),
            1,
            "the decline is a denied call: {denials:?}"
        );
        assert_eq!(
            denials[0].payload["reason"], "not_goal_writer",
            "the live event carries the same typed reason: {:?}",
            denials[0].payload
        );
    }

    /// **A TAKEN SLOT NAMES THE RECORD THAT HOLDS IT.** The console's holder is
    /// `console·operator` before and after a console restart, so a second device-scope begin is
    /// refused; without the open id and its purpose the restarted console could never adopt or end
    /// the record it left behind. The structured data is the device's own fact, not a claim.
    #[tokio::test]
    async fn an_already_open_refusal_names_the_open_transaction() {
        let (server, _config, _dir) = console_server("mcp-already-open-names-the-record");
        let scopes = vec!["*".to_owned()];
        let caller = super::Caller::Console {
            token_id: "operator",
            scopes: &scopes,
            allow_destructive: true,
            arrival: super::Arrival::Console,
            trace: None,
        };
        let first = server
            .handle(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/call",
                    "params": {
                        "name": "txn.begin",
                        "arguments": { "purpose": "your console on the machine" }
                    }
                }),
                caller,
            )
            .await;
        assert_eq!(first["result"]["isError"], json!(false), "{first}");
        let answer: Value = serde_json::from_str(
            first["result"]["content"][0]["text"]
                .as_str()
                .expect("a begin answers text"),
        )
        .expect("the begin answer is JSON");
        let txn = answer["txn"].as_str().expect("the minted id").to_owned();

        let second = server
            .handle(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "tools/call",
                    "params": {
                        "name": "txn.begin",
                        "arguments": { "purpose": "a second unit of work" }
                    }
                }),
                caller,
            )
            .await;

        assert_eq!(
            second["result"]["isError"],
            json!(true),
            "a taken slot is a refusal: {second}"
        );
        let sentence = second["result"]["content"][0]["text"]
            .as_str()
            .expect("the refusal is a sentence");
        assert!(
            sentence.contains("txn_already_open"),
            "the refusal keeps its kind: {second}"
        );
        assert_eq!(
            second["result"]["structuredContent"],
            json!({ "txn": txn, "purpose": "your console on the machine" }),
            "the refusal names the open record and its declared purpose: {second}"
        );
    }

    #[test]
    fn a_stable_alias_names_the_registry_tool() {
        assert_eq!(alias_target("runs_exec"), Some("runs.exec"));
        assert_eq!(alias_target("files_read"), Some("files.read"));
        // A name that reads flattened is still only an alias: the registry has no such exact tool.
        assert_eq!(alias_target("system_net_test"), Some("system.net_test"));
        // An exact registry name is never redirected, even when it reads like an alias.
        assert_eq!(alias_target("runs.exec"), None);
        assert_eq!(alias_target("no_such_tool"), None);
    }
}
