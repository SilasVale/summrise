//! The MCP handler's core types: the server, one call, its transaction resolution and answer.

use std::any::Any;
use std::sync::{Arc, Mutex};

use rmcp::model::Tool;
use summrise_core::{ClientAttribution, HolderKind, TaskId};

use super::*;

/// The device's MCP handler: one session per client, one registry for every session.
///
/// `Clone` is manual: a clone is one rmcp connection and starts with a fresh `session` handle
/// (its own `clientInfo` and current task), while every registry and the recent-call ring are
/// shared. Raw doors clone nothing per call; they read the registry's holder-current binding.
pub(crate) struct DeviceServer {
    pub(super) files_root: PathBuf,
    pub(super) files_shared_root: Option<PathBuf>,
    pub(super) store: Store,
    pub(super) release: Release,
    pub(super) memory: Arc<memory::Memory>,
    pub(super) records: Arc<records::Records>,
    pub(super) loops: Arc<loops::Loops>,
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
    /// This rmcp connection's own `clientInfo` and current task (fresh on every `Clone`).
    pub(super) session: super::session::SessionHandle,
    /// The bounded recent-call ring the task read endpoint serves.
    pub(super) calls: Arc<super::action_card::RecentCalls>,
    /// Local operator control: approval policy/pending, pause flags, in-flight cancellation,
    /// handover records and page presence. Boot-scoped; shared with the local page routes.
    pub(super) operator: Arc<crate::operator::OperatorState>,
}

impl Clone for DeviceServer {
    fn clone(&self) -> Self {
        DeviceServer {
            files_root: self.files_root.clone(),
            files_shared_root: self.files_shared_root.clone(),
            store: self.store.clone(),
            release: self.release.clone(),
            memory: Arc::clone(&self.memory),
            records: Arc::clone(&self.records),
            loops: Arc::clone(&self.loops),
            terminal: Arc::clone(&self.terminal),
            browser: Arc::clone(&self.browser),
            monitor: Arc::clone(&self.monitor),
            forwards: Arc::clone(&self.forwards),
            runs: Arc::clone(&self.runs),
            audit: Arc::clone(&self.audit),
            txns: Arc::clone(&self.txns),
            refusals: Arc::clone(&self.refusals),
            nonces: self.nonces.clone(),
            principal_replay: self.principal_replay.clone(),
            supervised: self.supervised,
            restart: self.restart.clone(),
            plugins: Arc::clone(&self.plugins),
            bus: self.bus.clone(),
            baselines: Arc::clone(&self.baselines),
            revocations: Arc::clone(&self.revocations),
            session: super::session::new_session(),
            calls: Arc::clone(&self.calls),
            operator: Arc::clone(&self.operator),
        }
    }
}

/// The per-call binding context a door parsed: `_meta.summrise`, the captured client attribution
/// and (on rmcp `/mcp`) the connection's own session handle. Raw doors pass `session: None`.
#[derive(Default)]
pub(crate) struct CallContext {
    pub(super) meta: super::call_meta::CallMeta,
    pub(super) client: Option<summrise_core::ClientAttribution>,
    /// The stable client id from the verified `X-Summrise-Client-Id` hint (display attribution and
    /// fleet-token task-holder scoping only; never authorization).
    pub(super) client_id: Option<String>,
    pub(super) session: Option<super::session::SessionHandle>,
    /// Where a target execution learns the task this call actually resolved (A4).
    pub(super) task_capture: Option<TaskCapture>,
    /// Whether this call arrived through an AI door and must satisfy the v2.2.16 hard contract
    /// (required client identity headers, running task for non-ambient work). Always true on the
    /// local `/mcp` registry; on a raw door only a mesh arrival whose gateway-stamped
    /// `_summrise_gateway_client` member carries `"contract": true`.
    pub(super) enforce_contract: bool,
}

/// The task id one call actually resolved, captured by the call path so a target execution can
/// write it on its group row without a second, racing task lookup.
///
/// The value is set when the gate resolves a task (explicit, inherited or current), when it
/// creates an auto task for the call, and when `task.begin` answers the task it minted.
#[derive(Clone, Default)]
pub(crate) struct TaskCapture(Arc<Mutex<Option<TaskId>>>);

impl TaskCapture {
    pub(crate) fn new() -> TaskCapture {
        TaskCapture::default()
    }

    pub(crate) fn set(&self, task: &TaskId) {
        let mut slot = self.0.lock().unwrap_or_else(|poison| poison.into_inner());
        *slot = Some(task.clone());
    }

    pub(crate) fn get(&self) -> Option<TaskId> {
        self.0
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
    }

    /// Forget a task the call created and then rolled back (the target row names no task).
    pub(crate) fn clear(&self) {
        let mut slot = self.0.lock().unwrap_or_else(|poison| poison.into_inner());
        *slot = None;
    }
}

/// One tool call, after a door has parsed whatever carried it.
///
/// The MCP door turns `tools/call` into this, the console channel turns its frame into this, and
/// the mesh turns its admitted request into this. Everything after is one path: policy, the
/// journal pair, the capability or plugin, and the answer.
#[allow(dead_code)]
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
    /// The task this call is bound to, when it rides one (its working transaction is `carried`).
    pub(super) task: Option<crate::txns::Task>,
    /// The in-plan step index the call named (`_meta.summrise.plan_step`), when valid.
    pub(super) plan_step: Option<usize>,
    /// The declared title of that step, when one was resolved.
    pub(super) step_title: Option<String>,
    /// A bare AI call that will run under a fresh ad-hoc task: the task is created after
    /// authorization succeeds (never for an unknown tool, denied token, refused audit or
    /// malformed `_meta`), so no ghost task or task event exists for a refused call.
    pub(super) auto_task: bool,
    /// When a bare AI call needs a new session while its current automatic task is at its
    /// session cap: that full task, retired after authorization/audit preflight and before the
    /// fresh automatic task begins. `None` for every other call.
    pub(super) supersede_auto: Option<summrise_core::TaskId>,
}

/// What the dispatch path answered, and the journal row the answer belongs to.
#[allow(dead_code)]
pub(crate) struct Answer {
    pub outcome: Result<CallToolResult, CallFailure>,
    pub journal_seq: Option<u64>,
}

impl DeviceServer {
    /// The verified credential key the AI tool profiles apply to for this caller.
    ///
    /// * `/mcp` (install token) → `install`;
    /// * `/mcp/all` (hostless fleet token) → `token:<record>`;
    /// * the local page bridge, legacy grants/tokens/principals and other non-AI doors → `None`
    ///   (their catalogue stays exactly the legacy one, internal `txn.*` tools included).
    pub(crate) fn ai_client_key(&self, caller: Caller<'_>) -> Option<String> {
        match caller {
            Caller::Owner => Some("install".to_owned()),
            Caller::Panel | Caller::Granted { .. } | Caller::Principal { .. } => None,
            Caller::Console { .. } | Caller::Direct { .. } => {
                let holder = caller.holder();
                if holder.kind == HolderKind::Token && holder.caller_device_id().is_some() {
                    holder.token_record_id().map(|id| format!("token:{id}"))
                } else {
                    None
                }
            }
        }
    }

    /// The catalogue for one caller: registry tools filtered by that credential's AI profile
    /// (`core` default / `full`), then plugin tools (which are not in the pinned profile tables
    /// and stay advertised). Internal/operator-only built-ins (`txn.*`, `browser.cast`,
    /// `plugins.add`/`remove`/`restart`) are in neither profile and never advertised to AI; the
    /// page/legacy doors keep the whole registry.
    pub(crate) fn advertised_tools_for(&self, caller: Caller<'_>) -> Vec<Tool> {
        let mut tools = self.advertised_tools();
        if let Some(key) = self.ai_client_key(caller) {
            let profile = self.operator.access.profile_for_key(&key);
            tools.retain(|tool| {
                let name = tool.name.as_ref();
                summrise_core::registry::tool(name).is_none()
                    || crate::operator::access::profile_allows(profile, name)
            });
        }
        tools
    }

    /// Record one stateful `/mcp` session at `initialize` (display attribution + presence).
    pub(crate) fn note_install_session(&self, client: Option<ClientAttribution>, now_ms: i64) {
        let session: Arc<dyn Any + Send + Sync> = Arc::clone(&self.session) as _;
        self.operator
            .access
            .observed
            .note_install_session(&session, client, now_ms);
    }

    /// Record activity on this stateful `/mcp` session (`tools/list` / `tools/call`).
    pub(crate) fn note_install_activity(&self, client: Option<ClientAttribution>, now_ms: i64) {
        let session: Arc<dyn Any + Send + Sync> = Arc::clone(&self.session) as _;
        self.operator
            .access
            .observed
            .note_install_activity(&session, client, now_ms);
    }

    /// Record fleet-token holder activity observed on this device (the target side of
    /// `/mcp/all`; the gateway records its own observations in `direct_mcp::caller`).
    pub(crate) fn note_fleet_caller(&self, caller: Caller<'_>, now_ms: i64) {
        if let Caller::Console { .. } | Caller::Direct { .. } = caller {
            let holder = caller.holder();
            if holder.kind == HolderKind::Token && holder.caller_device_id().is_some() {
                if let Some(record_id) = holder.token_record_id() {
                    self.operator
                        .access
                        .observed
                        .note_fleet_activity(record_id, None, now_ms);
                }
            }
        }
    }
}
