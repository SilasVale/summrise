//! The MCP handler's core types: the server, one call, its transaction resolution and answer.

use super::*;

/// The device's MCP handler: one session per client, one registry for every session.
#[derive(Clone)]
pub(crate) struct DeviceServer {
    pub(super) files_root: PathBuf,
    pub(super) files_shared_root: Option<PathBuf>,
    pub(super) store: Store,
    pub(super) release: Release,
    pub(super) memory: Arc<memory::Memory>,
    pub(super) terminal: Arc<terminal::PtyRegistry>,
    pub(super) browser: Arc<browser::BrowserRegistry>,
    pub(super) monitor: Arc<monitor::MonitorRegistry>,
    pub(super) forwards: Arc<forward::ForwardRegistry>,
    pub(super) runs: Arc<runs::Runs>,
    pub(super) audit: Arc<Audit>,
    pub(super) txns: Arc<TxnRegistry>,
    /// The per-caller/tool refusal rate limiter (O9): bounded, in-memory, process-scoped.
    pub(super) refusals: Arc<refusal::RefusalLimiter>,
    pub(super) nonces: crate::remote::NonceLog,
    /// Single-use holder proofs, shared with the ops/panel doors.
    pub(super) principal_replay: crate::principal::ReplayLog,
    pub(super) supervised: bool,
    pub(super) restart: restart::Hook,
    pub(super) plugins: Arc<PluginHost>,
    pub(super) bus: Option<Arc<summrise_bus::Bus>>,
    /// The one boot-scoped pre-write baseline store, shared with the panel. Captures at the
    /// `files.write` seam reach this instance; a restart builds a fresh one.
    pub(super) baselines: Arc<Baselines>,
    /// The pinned peer-revocation snapshot, shared by the console, mesh and admission doors.
    pub(super) revocations: Arc<crate::revocations::RevocationPin>,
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
pub(crate) struct TxnResolution {
    pub(super) policy: TxnPolicy,
    pub(super) session: Option<SessionRef>,
    pub(super) candidate: Option<TxnId>,
    pub(super) counted: Option<TxnId>,
    pub(super) carried: Option<TxnId>,
    /// Whether the caller named the transaction explicitly (a `txn` argument), as opposed to
    /// inheriting it from the session or the caller's device-scope slot. O9's owner close/diagnostic
    /// exemption applies only when nothing was named explicitly.
    pub(super) explicit: bool,
}

/// What the dispatch path answered, and the journal row the answer belongs to.
pub(crate) struct Answer {
    pub outcome: Result<CallToolResult, CallFailure>,
    pub journal_seq: Option<u64>,
}
