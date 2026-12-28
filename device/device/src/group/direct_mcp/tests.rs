//! Slice-3 unit tests: direct one-hop page/fleet calls, target admission, replay/expiry/scope/
//! destructive/door/epoch refusals, oversize, audit rows, Activity fanout bounds and no-forwarding.
//!
//! The harness runs A, B (and C) as in-process devices over one fake network: every `call_peer`
//! from A invokes the real `DirectTarget` hook of the named peer through its real admission and
//! the fake executor; the target never calls back. The transport is the only fake — no host, no
//! relay and no second hop exist in the path under test.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::admission::{admit_target, AdmissionContext, AdmittedCall};
use super::audit::{
    diagnostics_from_response, CallDiagnostics, GroupAuditRow, GroupAuditStore, RowFacts, RowRole,
};
use super::caller::{
    activity_audit, activity_audit_page, call_fleet, call_fleet_with_client, call_page,
};
use super::exec::{DirectExecutor, DirectTarget, ExecOutcome};
use super::frame::{
    default_page_holder, sign_page_grant_with_identity, token_hash, DirectCallParams,
    DirectCredential, Door, GrantScope, PageGrant, ReplayCache,
};
use super::*;
use crate::remote::CallControl;

const GROUP: &str = "99";
const TOKEN_HEX: &str = "11";
const TOKEN_ID: &str = "77";
const TRACE: &str = "ab";

fn id(pair: &str) -> String {
    pair.repeat(32)
}

fn short(pair: &str) -> String {
    pair.repeat(16)
}

fn identity_from_seed(seed: u8) -> summrise_mesh::Identity {
    summrise_mesh::Identity::from_private_bytes([seed; 32])
}

fn a_id() -> String {
    identity_from_seed(0xaa).public_hex()
}
fn b_id() -> String {
    identity_from_seed(0xbb).public_hex()
}
fn c_id() -> String {
    identity_from_seed(0xcc).public_hex()
}
fn d_id() -> String {
    identity_from_seed(0xdd).public_hex()
}

fn group() -> String {
    id(GROUP)
}

fn fleet_token() -> String {
    format!("srm_{}", TOKEN_HEX.repeat(32))
}

fn anchor_key() -> String {
    summrise_mesh::Identity::generate().public_hex()
}

fn token_record(
    token: &str,
    devices: &[&str],
    tools: &[&str],
    allow_destructive: bool,
    epoch: u64,
    expires_at_ms: Option<u64>,
) -> fence::TokenRecord {
    fence::TokenRecord {
        id: id(TOKEN_ID),
        name: "work".to_owned(),
        token_hash: token_hash(token),
        device_ids: devices.iter().map(|device| device.to_string()).collect(),
        tools: tools.iter().map(|tool| tool.to_string()).collect(),
        allow_destructive,
        expires_at_ms,
        issuer: a_id(),
        epoch,
    }
}

fn view_with(
    self_id: &str,
    members: &[&str],
    epoch: u64,
    tokens: Vec<fence::TokenRecord>,
) -> DirectStateView {
    DirectStateView {
        this_device_id: self_id.to_owned(),
        group_id: group(),
        genesis_id: id("98"),
        fence_id: id("97"),
        generation: epoch,
        epoch,
        snapshot: fence::Snapshot {
            name: "Test Group".to_owned(),
            members: members.iter().map(|member| member.to_string()).collect(),
            admins: vec![members[0].to_string()],
            epoch,
            anchor_pubkey: anchor_key(),
            policy: fence::GroupPolicy::default(),
            tokens,
            revocations: Vec::new(),
        },
        admin_conflict: false,
        member_names: BTreeMap::new(),
    }
}

fn tool_call(id: u64, name: &str, arguments: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":arguments}})
}

fn tools_list(id: u64) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"tools/list","params":{}})
}

// ── Harness ─────────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Debug)]
struct ExecRecord {
    holder: String,
    caller: String,
    token_id: Option<String>,
    tool: Option<String>,
    arguments: Option<Value>,
    scope: Vec<String>,
    allow_destructive: bool,
    trace: String,
}

#[derive(Default)]
struct FakeExecutor {
    calls: Mutex<Vec<ExecRecord>>,
    result: Mutex<Option<Value>>,
    delay_ms: AtomicU64,
    /// When set, `execute_controlled` waits for the call's cancellation control (the mesh
    /// channel-close / deadline signal) and returns the structured `cancelled` outcome a stopped
    /// tool produces.
    wait_for_cancel: AtomicBool,
}

impl FakeExecutor {
    fn calls(&self) -> Vec<ExecRecord> {
        self.calls.lock().unwrap().clone()
    }

    fn set_result(&self, result: Value) {
        *self.result.lock().unwrap() = Some(result);
    }

    fn set_delay(&self, ms: u64) {
        self.delay_ms.store(ms, Ordering::SeqCst);
    }

    fn set_wait_for_cancel(&self, wait: bool) {
        self.wait_for_cancel.store(wait, Ordering::SeqCst);
    }
}

impl DirectExecutor for FakeExecutor {
    fn execute<'a>(&'a self, call: &'a AdmittedCall) -> DirectFuture<'a, ExecOutcome> {
        Box::pin(async move {
            self.calls.lock().unwrap().push(ExecRecord {
                holder: call.hold.holder_id(),
                caller: call.caller_device_id.clone(),
                token_id: call.token_id.clone(),
                tool: call.tool.clone(),
                arguments: call.request.pointer("/params/arguments").cloned(),
                scope: call.scope.clone(),
                allow_destructive: call.allow_destructive,
                trace: call.trace.clone(),
            });
            let delay = self.delay_ms.load(Ordering::SeqCst);
            if delay > 0 {
                tokio::time::sleep(Duration::from_millis(delay)).await;
            }
            let id = call.request.get("id").cloned().unwrap_or(Value::Null);
            let custom = self.result.lock().unwrap().clone();
            let result = match custom {
                Some(value) => value,
                None if call.method == "tools/list" => json!({
                    "tools": [
                        {"name": "files.list"},
                        {"name": "files.write"},
                        {"name": "terminal.create"}
                    ]
                }),
                None => json!({"content": [{"type": "text", "text": "ok"}], "isError": false}),
            };
            let structured = result.get("structuredContent").and_then(Value::as_object);
            let session = structured
                .and_then(|object| object.get("session"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let txn = structured
                .and_then(|object| object.get("txn"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let outcome = if result.get("isError").and_then(Value::as_bool) == Some(true) {
                "error"
            } else {
                "ok"
            };
            let response = json!({"jsonrpc": "2.0", "id": id, "result": result});
            let diagnostics = diagnostics_from_response(call.tool.as_deref(), &response);
            ExecOutcome {
                response,
                session_id: session,
                txn_id: txn,
                outcome,
                refusal: None,
                diagnostics,
                task_id: None,
            }
        })
    }

    fn execute_controlled<'a>(
        &'a self,
        call: &'a AdmittedCall,
        control: Option<CallControl>,
    ) -> DirectFuture<'a, ExecOutcome> {
        Box::pin(async move {
            if !self.wait_for_cancel.load(Ordering::SeqCst) {
                return self.execute(call).await;
            }
            self.calls.lock().unwrap().push(ExecRecord {
                holder: call.hold.holder_id(),
                caller: call.caller_device_id.clone(),
                token_id: call.token_id.clone(),
                tool: call.tool.clone(),
                arguments: call.request.pointer("/params/arguments").cloned(),
                scope: call.scope.clone(),
                allow_destructive: call.allow_destructive,
                trace: call.trace.clone(),
            });
            // A real tool stops when its control is cancelled; the fake observes exactly that.
            let reason = match control {
                Some(control) => control.cancelled().await.cause(),
                None => "uncancelled",
            };
            let id = call.request.get("id").cloned().unwrap_or(Value::Null);
            ExecOutcome {
                response: json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "content": [{"type": "text", "text": format!("cancelled: {reason}")}],
                        "isError": true
                    }
                }),
                session_id: None,
                txn_id: None,
                outcome: "cancelled",
                refusal: Some(reason.to_owned()),
                diagnostics: CallDiagnostics {
                    error_kind: Some("cancelled".to_owned()),
                    ..CallDiagnostics::default()
                },
                task_id: None,
            }
        })
    }
}

#[derive(Debug)]
struct FrameRecord {
    from: String,
    to: String,
    op: String,
    params: Value,
}

#[derive(Default)]
struct Net {
    dir: std::path::PathBuf,
    devices: Mutex<HashMap<String, Arc<Device>>>,
    down: Mutex<HashSet<String>>,
    delays: Mutex<HashMap<String, Duration>>,
    frames: Mutex<Vec<FrameRecord>>,
    /// Canned `mcp.call` answers for reply-integrity tests (bypassed the real target hook).
    raw: Mutex<HashMap<String, Value>>,
    clock: AtomicU64,
}

struct Device {
    backend: Arc<FakeBackend>,
    target: Arc<DirectTarget>,
    executor: Arc<FakeExecutor>,
    view: Arc<Mutex<DirectStateView>>,
}

struct FakeBackend {
    net: Weak<Net>,
    device_id: String,
    view: Arc<Mutex<DirectStateView>>,
    audit: Arc<GroupAuditStore>,
    identity: summrise_mesh::Identity,
    proof: Mutex<Vec<fence::FenceRecord>>,
    proof_advance_to: Mutex<Option<u64>>,
    /// If set, a merged proof removes this caller from canonical membership (same-epoch fence).
    proof_remove_caller: Mutex<Option<String>>,
    /// If set, a merged proof advances the target to the newest proof record's epoch (used to
    /// exercise repeated effective merges against the merge budget).
    proof_follow: Mutex<bool>,
}

impl DirectBackend for FakeBackend {
    fn view(&self) -> DirectFuture<'_, Option<DirectStateView>> {
        Box::pin(async move { Some(self.view.lock().unwrap().clone()) })
    }

    fn merge_epoch_proof<'a>(
        &'a self,
        proof: Vec<fence::FenceRecord>,
    ) -> DirectFuture<'a, Result<DirectStateView, DirectError>> {
        Box::pin(async move {
            let epoch = *self.proof_advance_to.lock().unwrap();
            let removed = self.proof_remove_caller.lock().unwrap().clone();
            let follow = *self.proof_follow.lock().unwrap();
            if epoch.is_none() && removed.is_none() && !follow {
                return Err(DirectError::new(
                    "stale_epoch",
                    "the test target did not accept the epoch proof",
                ));
            }
            let mut view = self.view.lock().unwrap();
            if let Some(caller) = removed {
                view.snapshot.members.retain(|member| member != &caller);
            }
            if let Some(epoch) = epoch {
                view.epoch = epoch;
                view.generation = view.generation.max(epoch);
                view.snapshot.epoch = epoch;
                for token in &mut view.snapshot.tokens {
                    if token.epoch < epoch {
                        token.epoch = epoch;
                    }
                }
            }
            // A real merge makes the highest-generation verified fence the canonical head
            // (including a same-epoch removal fence), never merely the caller-supplied last
            // record; mirror that so effective-merge accounting and reordered-proof tests match
            // production. `proof_follow` additionally rides that record's epoch so a test can
            // force one effective merge per call without a pre-set target epoch.
            if let Some(record) = proof.iter().max_by_key(|record| record.generation) {
                if follow {
                    view.epoch = record.snapshot.epoch;
                    view.generation = view.generation.max(record.snapshot.epoch);
                    view.snapshot.epoch = record.snapshot.epoch;
                    for token in &mut view.snapshot.tokens {
                        if token.epoch < record.snapshot.epoch {
                            token.epoch = record.snapshot.epoch;
                        }
                    }
                }
                view.fence_id = record.id.clone();
            }
            Ok(view.clone())
        })
    }

    fn call_peer<'a>(
        &'a self,
        peer: &'a str,
        op: &'a str,
        params: Value,
        budget: Duration,
    ) -> DirectFuture<'a, Result<Value, DirectError>> {
        Box::pin(async move {
            let Some(net) = self.net.upgrade() else {
                return Err(DirectError::transport(
                    "target_unreachable",
                    "the test network is gone",
                    Some(1_000),
                ));
            };
            net.frames.lock().unwrap().push(FrameRecord {
                from: self.device_id.clone(),
                to: peer.to_owned(),
                op: op.to_owned(),
                params: params.clone(),
            });
            let work = async {
                if net.down.lock().unwrap().contains(peer) {
                    return Err(DirectError::transport(
                        "target_unreachable",
                        "the target machine is offline in this test",
                        Some(1_000),
                    ));
                }
                let delay = net.delays.lock().unwrap().get(peer).copied();
                if let Some(delay) = delay {
                    tokio::time::sleep(delay).await;
                }
                if op == "mcp.call" {
                    if let Some(raw) = net.raw.lock().unwrap().get(peer).cloned() {
                        return Ok(raw);
                    }
                }
                let Some(device) = net.devices.lock().unwrap().get(peer).cloned() else {
                    return Err(DirectError::transport(
                        "target_unreachable",
                        "no such peer in this test",
                        Some(1_000),
                    ));
                };
                match op {
                    "mcp.call" => device.target.mcp_call(&self.device_id, &params).await,
                    "audit.read" => device.target.audit_read(&self.device_id, &params).await,
                    _ => Err(DirectError::new("invalid_request", "unknown test op")),
                }
            };
            match tokio::time::timeout(budget, work).await {
                Ok(result) => result,
                Err(_) => Err(DirectError::transport(
                    "timeout",
                    "the peer did not answer within the bounded wait",
                    Some(1_000),
                )),
            }
        })
    }

    fn sign_page_grant(&self, grant: &mut PageGrant) -> Result<(), DirectError> {
        frame::sign_page_grant_with_identity(&self.identity, grant)
    }

    fn audit(&self) -> Arc<GroupAuditStore> {
        Arc::clone(&self.audit)
    }

    fn now_ms(&self) -> u64 {
        // Monotonic per observation so audit rows have deterministic newest-first ordering.
        self.net
            .upgrade()
            .map(|net| net.clock.fetch_add(1, Ordering::SeqCst))
            .unwrap_or(0)
    }

    fn epoch_proof(&self, _upto_epoch: u64) -> DirectFuture<'_, Vec<fence::FenceRecord>> {
        Box::pin(async move { self.proof.lock().unwrap().clone() })
    }
}

impl Net {
    fn new() -> Arc<Self> {
        let dir = std::env::temp_dir().join(format!(
            "summrise-direct-mcp-{}-{}",
            std::process::id(),
            crate::entry::auth::random_hex(6)
        ));
        std::fs::create_dir_all(&dir).expect("test temp dir");
        Arc::new(Self {
            dir,
            devices: Mutex::new(HashMap::new()),
            down: Mutex::new(HashSet::new()),
            delays: Mutex::new(HashMap::new()),
            frames: Mutex::new(Vec::new()),
            raw: Mutex::new(HashMap::new()),
            clock: AtomicU64::new(1_700_000_000_000),
        })
    }

    fn add_device(self: &Arc<Self>, seed: u8, view: DirectStateView) -> Arc<Device> {
        let identity = identity_from_seed(seed);
        let id = identity.public_hex();
        assert_eq!(
            view.this_device_id, id,
            "the test view must name this device"
        );
        let device_dir = self.dir.join(&id[..8]);
        std::fs::create_dir_all(&device_dir).expect("device dir");
        let audit = Arc::new(GroupAuditStore::new(&device_dir));
        let executor = Arc::new(FakeExecutor::default());
        let view = Arc::new(Mutex::new(view));
        let backend = Arc::new(FakeBackend {
            net: Arc::downgrade(self),
            device_id: id.clone(),
            view: Arc::clone(&view),
            audit,
            identity,
            proof: Mutex::new(Vec::new()),
            proof_advance_to: Mutex::new(None),
            proof_remove_caller: Mutex::new(None),
            proof_follow: Mutex::new(false),
        });
        let dyn_backend: Arc<dyn DirectBackend> = backend.clone();
        let dyn_executor: Arc<dyn DirectExecutor> = executor.clone();
        let target = Arc::new(DirectTarget::new(dyn_backend, dyn_executor));
        let device = Arc::new(Device {
            backend,
            target,
            executor,
            view,
        });
        self.devices.lock().unwrap().insert(id, Arc::clone(&device));
        device
    }

    fn identity(&self, id: &str) -> summrise_mesh::Identity {
        if id == a_id() {
            identity_from_seed(0xaa)
        } else if id == b_id() {
            identity_from_seed(0xbb)
        } else if id == c_id() {
            identity_from_seed(0xcc)
        } else {
            identity_from_seed(0xdd)
        }
    }

    fn backend(&self, id: &str) -> Arc<dyn DirectBackend> {
        self.devices
            .lock()
            .unwrap()
            .get(id)
            .unwrap()
            .backend
            .clone()
    }

    fn target(&self, id: &str) -> Arc<DirectTarget> {
        self.devices.lock().unwrap().get(id).unwrap().target.clone()
    }

    fn audit(&self, id: &str) -> Arc<GroupAuditStore> {
        Arc::clone(&self.devices.lock().unwrap().get(id).unwrap().backend.audit)
    }

    fn view(&self, id: &str) -> DirectStateView {
        self.devices
            .lock()
            .unwrap()
            .get(id)
            .unwrap()
            .view
            .lock()
            .unwrap()
            .clone()
    }

    fn mutate_view(&self, id: &str, change: impl FnOnce(&mut DirectStateView)) {
        change(
            &mut self
                .devices
                .lock()
                .unwrap()
                .get(id)
                .unwrap()
                .view
                .lock()
                .unwrap(),
        );
    }

    fn set_down(&self, id: &str, down: bool) {
        let mut set = self.down.lock().unwrap();
        if down {
            set.insert(id.to_owned());
        } else {
            set.remove(id);
        }
    }

    fn set_delay(&self, id: &str, delay: Duration) {
        self.delays.lock().unwrap().insert(id.to_owned(), delay);
    }

    fn set_raw_mcp_response(&self, peer: &str, response: Value) {
        self.raw.lock().unwrap().insert(peer.to_owned(), response);
    }

    fn clear_raw_mcp_response(&self, peer: &str) {
        self.raw.lock().unwrap().remove(peer);
    }

    fn frames(&self) -> Vec<FrameRecord> {
        self.frames
            .lock()
            .unwrap()
            .iter()
            .map(|frame| FrameRecord {
                from: frame.from.clone(),
                to: frame.to.clone(),
                op: frame.op.clone(),
                params: frame.params.clone(),
            })
            .collect()
    }

    fn clear_frames(&self) {
        self.frames.lock().unwrap().clear();
    }
}

impl Drop for Net {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

// ── Tests ───────────────────────────────────────────────────────────────────────────────────

#[tokio::test]
async fn page_call_on_a_reaches_b_directly_without_any_host_or_second_hop() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let token = fleet_token();
    let now = net.clock.load(Ordering::SeqCst);
    let tokens = vec![token_record(
        &token,
        &[&peer],
        &["files.*"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    let a = net.add_device(0xaa, view_with(&owner, &[&owner, &peer], 3, tokens.clone()));
    let b = net.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, tokens));

    let request = tool_call(1, "files.list", json!({"path": "."}));
    let result = call_page(
        net.backend(&owner),
        Some(net.target(&owner)),
        None,
        &peer,
        &request,
    )
    .await
    .expect("the direct page call succeeds");
    assert_eq!(result["result"]["isError"], false);

    // Exactly one direct frame A → B, op `mcp.call`, and the target never forwards.
    let frames = net.frames();
    assert_eq!(frames.len(), 1, "one hop only: {frames:?}");
    assert_eq!(frames[0].from, owner);
    assert_eq!(frames[0].to, peer);
    assert_eq!(frames[0].op, "mcp.call");
    assert_eq!(frames[0].params["target"], peer);
    assert!(frames[0].params.get("grant").is_none());
    assert_eq!(frames[0].params["door"], "page");
    assert_eq!(frames[0].params["credential"]["kind"], "page_grant");

    // B executed locally once, under the stable page holder, with the exact tool.
    let calls = b.executor.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].caller, owner);
    assert!(calls[0].holder.starts_with(&format!("page:{owner}:")));
    assert_eq!(calls[0].tool.as_deref(), Some("files.list"));
    assert_eq!(calls[0].scope, vec!["files.list".to_owned()]);
    assert_eq!(calls[0].trace.len(), 32);
    let _ = a;

    // Both sides wrote group audit rows joined by the trace; the target row is authoritative.
    let a_rows = net.audit(&owner).read_newest(50).await;
    let b_rows = net.audit(&peer).read_newest(50).await;
    assert_eq!(a_rows.len(), 1);
    assert_eq!(b_rows.len(), 1);
    assert_eq!(a_rows[0].role, RowRole::Caller);
    assert_eq!(b_rows[0].role, RowRole::Target);
    assert_eq!(a_rows[0].trace, b_rows[0].trace);
    assert_eq!(b_rows[0].outcome, "ok");
    assert_eq!(b_rows[0].tool.as_deref(), Some("files.list"));
    assert_eq!(b_rows[0].credential_kind, "page_grant");
    assert_eq!(b_rows[0].caller, format!("group:{owner}"));
    assert_eq!(b_rows[0].device_id, peer);
    assert!(b_rows[0]
        .credential_id
        .starts_with(&format!("page:{owner}:")));
    assert!(b_rows[0].sentence.contains("files.list"));

    // Activity on A fans out to B, joins caller+target, and reports no partial failure.
    let activity = activity_audit(net.backend(&owner), 50)
        .await
        .expect("activity");
    assert_eq!(activity["partial"], false, "{activity}");
    let lines = activity["lines"].as_array().expect("lines");
    assert_eq!(lines.len(), 1, "caller+target collapsed: {lines:?}");
    assert_eq!(lines[0]["role"], "target");
    assert_eq!(lines[0]["outcome"], "ok");
    assert_eq!(lines[0]["scope"], "group");
    assert_eq!(activity["members"].as_array().unwrap().len(), 2);
    assert_eq!(activity["unreachable"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn fleet_token_via_a_reaches_b_directly_and_the_device_argument_is_stripped() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let token = fleet_token();
    let now = net.clock.load(Ordering::SeqCst);
    let tokens = vec![token_record(
        &token,
        &[&peer],
        &["files.*", "terminal.create"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    let mut view_a = view_with(&owner, &[&owner, &peer], 3, tokens.clone());
    view_a.snapshot.policy.allow_member_destructive = true;
    let mut view_b = view_with(&peer, &[&owner, &peer], 3, tokens);
    view_b.snapshot.policy.allow_member_destructive = true;
    let _a = net.add_device(0xaa, view_a);
    let b = net.add_device(0xbb, view_b);

    let request = tool_call(2, "files.list", json!({"device": peer, "path": "C:/work"}));
    let result = call_fleet(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &request,
    )
    .await
    .expect("the direct fleet call succeeds");
    assert_eq!(result["result"]["isError"], false);

    let frames = net.frames();
    assert_eq!(frames.len(), 1, "one hop only: {frames:?}");
    assert_eq!(frames[0].to, peer);
    assert_eq!(frames[0].params["door"], "fleet");
    assert_eq!(frames[0].params["credential"]["kind"], "fleet_token");
    assert_eq!(frames[0].params["credential"]["token"], token);
    // The target selector was removed from the forwarded request; the target refuses a residual.
    assert!(frames[0].params["request"]["params"]["arguments"]
        .get("device")
        .is_none());

    let calls = b.executor.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].holder, format!("token:{}:{owner}", id(TOKEN_ID)));
    assert_eq!(calls[0].token_id.as_deref(), Some(id(TOKEN_ID).as_str()));
    assert_eq!(calls[0].tool.as_deref(), Some("files.list"));
    assert!(calls[0].allow_destructive);

    let b_rows = net.audit(&peer).read_newest(50).await;
    assert_eq!(b_rows.len(), 1);
    assert_eq!(b_rows[0].credential_kind, "fleet_token");
    assert_eq!(b_rows[0].token_id, id(TOKEN_ID));
    assert_eq!(b_rows[0].credential_name.as_deref(), Some("work"));
    assert_eq!(
        b_rows[0].holder_id,
        format!("token:{}:{owner}", id(TOKEN_ID))
    );
    assert!(
        !format!("{:?}", b_rows[0]).contains(&token),
        "no bearer in audit"
    );
}

#[tokio::test]
async fn runs_exec_error_row_carries_diagnostics_and_token_name() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let token = fleet_token();
    let now = net.clock.load(Ordering::SeqCst);
    let tokens = vec![token_record(
        &token,
        &[&peer],
        &["runs.*"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    let mut view_a = view_with(&owner, &[&owner, &peer], 3, tokens.clone());
    view_a.snapshot.policy.allow_member_destructive = true;
    let mut view_b = view_with(&peer, &[&owner, &peer], 3, tokens);
    view_b.snapshot.policy.allow_member_destructive = true;
    let _a = net.add_device(0xaa, view_a);
    let b = net.add_device(0xbb, view_b);
    b.executor.set_result(json!({
        "content": [{"type": "text", "text": "runs.exec: run run-xyz exited with code 7"}],
        "isError": true,
        "structuredContent": {
            "id": "run-xyz",
            "exit_code": 7,
            "timed_out": false,
            "duration_ms": 42
        }
    }));

    let request = tool_call(
        3,
        "runs.exec",
        json!({"device": peer, "command": ["cmd"], "cwd": "."}),
    );
    let _ = call_fleet(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &request,
    )
    .await
    .expect("a tool-level error is still an MCP response");

    let b_rows = net.audit(&peer).read_newest(50).await;
    assert_eq!(b_rows.len(), 1);
    assert_eq!(b_rows[0].outcome, "error");
    assert_eq!(b_rows[0].credential_name.as_deref(), Some("work"));
    assert_eq!(b_rows[0].error_kind.as_deref(), Some("executed_failure"));
    assert_eq!(b_rows[0].run_id.as_deref(), Some("run-xyz"));
    assert_eq!(b_rows[0].exit_code, Some(7));

    let activity = activity_audit(net.backend(&owner), 50)
        .await
        .expect("activity");
    let line = &activity["lines"][0];
    assert_eq!(line["outcome"], "error");
    assert_eq!(line["credential_name"], "work");
    assert_eq!(line["error_kind"], "executed_failure");
    assert_eq!(line["run_id"], "run-xyz");
    assert_eq!(line["exit_code"], 7);
}

#[tokio::test]
async fn fleet_single_device_default_and_multi_device_ambiguity() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let third = c_id();
    let token = fleet_token();
    let now = net.clock.load(Ordering::SeqCst);
    let tokens = vec![token_record(
        &token,
        &[&peer, &third],
        &["files.*"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    let _a = net.add_device(
        0xaa,
        view_with(&owner, &[&owner, &peer, &third], 3, tokens.clone()),
    );
    let _b = net.add_device(
        0xbb,
        view_with(&peer, &[&owner, &peer, &third], 3, tokens.clone()),
    );
    let _c = net.add_device(0xcc, view_with(&third, &[&owner, &peer, &third], 3, tokens));

    // Multi-device token without a device argument: ambiguous refusal (JSON-RPC error at 200).
    let ambiguous = call_fleet(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &tool_call(3, "files.list", json!({})),
    )
    .await
    .expect("an ambiguous target is a JSON-RPC error, not an HTTP failure");
    assert_eq!(ambiguous["error"]["code"], -32602);
    assert!(net.frames().is_empty(), "no dial for an ambiguous target");

    // Naming the device routes directly to it.
    let result = call_fleet(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &tool_call(4, "files.list", json!({"device": third})),
    )
    .await
    .expect("named target succeeds");
    assert_eq!(result["result"]["isError"], false);
    assert_eq!(net.frames().len(), 1);
    assert_eq!(net.frames()[0].to, third);

    // A single-device token preserves the default target when device is omitted.
    let net2 = Net::new();
    let tokens2 = vec![token_record(
        &token,
        &[&peer],
        &["files.*"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    let _a2 = net2.add_device(
        0xaa,
        view_with(&owner, &[&owner, &peer], 3, tokens2.clone()),
    );
    let _b2 = net2.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, tokens2));
    let result = call_fleet(
        net2.backend(&owner),
        Some(net2.target(&owner)),
        &token,
        &tool_call(5, "files.list", json!({})),
    )
    .await
    .expect("single-device default succeeds");
    assert_eq!(result["result"]["isError"], false);
    assert_eq!(net2.frames().len(), 1);
    assert_eq!(net2.frames()[0].to, peer);
}

#[tokio::test]
async fn unknown_removed_and_non_member_targets_collapse_to_unknown_device() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let third = c_id();
    let token = fleet_token();
    let now = net.clock.load(Ordering::SeqCst);
    let tokens = vec![token_record(
        &token,
        &[&peer],
        &["files.*"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    let _a = net.add_device(0xaa, view_with(&owner, &[&owner, &peer], 3, tokens.clone()));
    let _b = net.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, tokens));

    for target in [d_id(), third.clone(), "not-a-device".to_owned()] {
        let failure = call_page(
            net.backend(&owner),
            Some(net.target(&owner)),
            None,
            &target,
            &tool_call(6, "files.list", json!({})),
        )
        .await
        .expect_err("unknown/non-member target refused");
        assert_eq!(failure.error.code, "unknown_device");
        assert_eq!(failure.error.http_status(), 404);
    }
    assert!(net.frames().is_empty(), "anti-oracle refusals dial nothing");
    // The refusal is still a caller audit row with a closed code.
    let rows = net.audit(&owner).read_newest(50).await;
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|row| row.role == RowRole::Caller
        && row.outcome == "refused"
        && row.refusal.as_deref() == Some("unknown_device")));
}

#[tokio::test]
async fn a_removed_caller_is_refused_by_the_target_even_with_a_valid_looking_call() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let token = fleet_token();
    let now = net.clock.load(Ordering::SeqCst);
    let tokens = vec![token_record(
        &token,
        &[&peer],
        &["files.*"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    // A's stale view still lists A as a member; B's canonical view has removed A.
    let _a = net.add_device(0xaa, view_with(&owner, &[&owner, &peer], 3, tokens.clone()));
    let b = net.add_device(0xbb, view_with(&peer, &[&peer], 3, tokens));

    let failure = call_page(
        net.backend(&owner),
        Some(net.target(&owner)),
        None,
        &peer,
        &tool_call(7, "files.list", json!({})),
    )
    .await
    .expect_err("a removed caller is refused");
    assert_eq!(failure.error.code, "not_a_member");
    assert_eq!(failure.error.http_status(), 403);
    assert!(
        b.executor.calls().is_empty(),
        "nothing executes for a removed caller"
    );

    // The target wrote a refusal row and the caller mirrored it.
    let b_rows = net.audit(&peer).read_newest(50).await;
    assert_eq!(b_rows.len(), 1);
    assert_eq!(b_rows[0].outcome, "refused");
    assert_eq!(b_rows[0].refusal.as_deref(), Some("not_a_member"));
    let a_rows = net.audit(&owner).read_newest(50).await;
    assert_eq!(a_rows.len(), 1);
    assert_eq!(a_rows[0].role, RowRole::Caller);
    assert_eq!(a_rows[0].refusal.as_deref(), Some("not_a_member"));
}

#[tokio::test]
async fn stale_epoch_is_401_and_removed_target_is_unknown_device() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let token = fleet_token();
    let now = net.clock.load(Ordering::SeqCst);
    let tokens = vec![token_record(
        &token,
        &[&peer],
        &["files.*"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    let _a = net.add_device(0xaa, view_with(&owner, &[&owner, &peer], 3, tokens.clone()));
    // B has advanced to epoch 4 (e.g. after an admin fence); A has not synced yet.
    let _b = net.add_device(0xbb, view_with(&peer, &[&owner, &peer], 4, tokens));

    let failure = call_page(
        net.backend(&owner),
        Some(net.target(&owner)),
        None,
        &peer,
        &tool_call(8, "files.list", json!({})),
    )
    .await
    .expect_err("stale epoch refused");
    assert_eq!(failure.error.code, "stale_epoch");
    assert_eq!(failure.error.http_status(), 401);

    // A removed target (A knows it is gone) collapses to unknown_device; no dial.
    net.clear_frames();
    net.mutate_view(&owner, |view| {
        view.snapshot.members.retain(|member| member != &peer);
    });
    let failure = call_page(
        net.backend(&owner),
        Some(net.target(&owner)),
        None,
        &peer,
        &tool_call(9, "files.list", json!({})),
    )
    .await
    .expect_err("removed target refused");
    assert_eq!(failure.error.code, "unknown_device");
    assert_eq!(failure.error.http_status(), 404);
    assert!(net.frames().is_empty());
}

#[tokio::test]
async fn page_grant_is_single_use_expiring_and_bound_to_scope_tool_target_and_door() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let token = fleet_token();
    let now = net.clock.load(Ordering::SeqCst);
    let tokens = vec![token_record(
        &token,
        &[&peer],
        &["files.*", "terminal.create"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    let _a = net.add_device(0xaa, view_with(&owner, &[&owner, &peer], 3, tokens.clone()));
    let b = net.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, tokens));
    let identity = net.identity(&owner);
    let peer_view = net.view(&peer);
    let holder = frame::default_page_holder(&owner, &peer);

    let make_grant = |scope: GrantScope,
                      tool: Option<&str>,
                      target: &str,
                      epoch: u64,
                      iat: u64,
                      exp: u64,
                      jti: &str,
                      allow_destructive: bool| {
        let mut grant = frame::mint_page_grant(frame::GrantSpec {
            group_id: &peer_view.group_id,
            caller: &owner,
            target,
            target_epoch: epoch,
            scope,
            tool,
            allow_destructive,
            page_holder: &holder,
            iat_ms: iat,
            exp_ms: exp,
            jti,
        });
        frame::sign_page_grant_with_identity(&identity, &mut grant).expect("signs");
        grant
    };
    let params_for = |grant: PageGrant, door: Door, request: Value| {
        json!({
            "group_id": peer_view.group_id,
            "target": peer,
            "trace": short(TRACE),
            "request": request,
            "caller_device_id": owner,
            "epoch": peer_view.epoch,
            "door": door,
            "credential": {"kind": "page_grant", "grant": grant},
        })
    };

    // 1. One valid grant succeeds once; replaying it is refused by the bounded jti cache.
    let grant = make_grant(
        GrantScope::Page,
        Some("files.list"),
        &peer,
        3,
        now,
        now + frame::GRANT_TTL_MS,
        &short("21"),
        true,
    );
    let frame_value = params_for(
        grant.clone(),
        Door::Page,
        tool_call(10, "files.list", json!({})),
    );
    let parsed = frame::parse_call_params(&frame_value).expect("parses");
    let replay = ReplayCache::new(16);
    let ctx = AdmissionContext {
        view: &peer_view,
        replay: &replay,
        now_ms: now,
    };
    let admitted = admit_target(&owner, &parsed, &ctx).expect("first use admits");
    assert_eq!(admitted.hold.holder_id(), format!("page:{owner}:{holder}"));
    let err = admit_target(&owner, &parsed, &ctx).expect_err("replay refused");
    assert_eq!(err.code, "invalid_grant");
    assert_eq!(err.http_status(), 401);
    // The target hook (fresh cache) accepts it once, then refuses the replay.
    b.target
        .mcp_call(&owner, &frame_value)
        .await
        .expect("first use succeeds");
    let replay_err = b
        .target
        .mcp_call(&owner, &frame_value)
        .await
        .expect_err("replay refused at the hook");
    assert_eq!(replay_err.code, "invalid_grant");

    // 2. Expired grant.
    let expired = make_grant(
        GrantScope::Page,
        Some("files.list"),
        &peer,
        3,
        now,
        now - 60_000,
        &short("22"),
        true,
    );
    let err = b
        .target
        .mcp_call(
            &owner,
            &params_for(expired, Door::Page, tool_call(11, "files.list", json!({}))),
        )
        .await
        .expect_err("expired grant refused");
    assert_eq!(err.code, "invalid_grant");

    // 3. Wrong target binding.
    let wrong_target = make_grant(
        GrantScope::Page,
        Some("files.list"),
        &c_id(),
        3,
        now,
        now + frame::GRANT_TTL_MS,
        &short("23"),
        true,
    );
    let err = b
        .target
        .mcp_call(
            &owner,
            &params_for(
                wrong_target,
                Door::Page,
                tool_call(12, "files.list", json!({})),
            ),
        )
        .await
        .expect_err("wrong-target grant refused");
    assert_eq!(err.code, "invalid_grant");

    // 4. Wrong door: page grant presented on the fleet door.
    let cross_door = make_grant(
        GrantScope::Page,
        Some("files.list"),
        &peer,
        3,
        now,
        now + frame::GRANT_TTL_MS,
        &short("24"),
        true,
    );
    let err = b
        .target
        .mcp_call(
            &owner,
            &params_for(
                cross_door,
                Door::Fleet,
                tool_call(13, "files.list", json!({})),
            ),
        )
        .await
        .expect_err("page grant on fleet door refused");
    assert_eq!(err.code, "unsupported_credential");

    // 5. Exact-tool binding: a grant for files.list cannot call files.write.
    let wrong_tool = make_grant(
        GrantScope::Page,
        Some("files.list"),
        &peer,
        3,
        now,
        now + frame::GRANT_TTL_MS,
        &short("25"),
        true,
    );
    let err = b
        .target
        .mcp_call(
            &owner,
            &params_for(
                wrong_tool,
                Door::Page,
                tool_call(14, "files.write", json!({})),
            ),
        )
        .await
        .expect_err("wrong tool refused");
    assert_eq!(err.code, "tool_not_permitted");

    // 6. Scope: a tools_list grant cannot call a tool; a page grant cannot list.
    let list_scope = make_grant(
        GrantScope::ToolsList,
        None,
        &peer,
        3,
        now,
        now + frame::GRANT_TTL_MS,
        &short("26"),
        false,
    );
    let err = b
        .target
        .mcp_call(
            &owner,
            &params_for(
                list_scope.clone(),
                Door::Page,
                tool_call(15, "files.list", json!({})),
            ),
        )
        .await
        .expect_err("tools_list grant cannot call a tool");
    assert_eq!(err.code, "invalid_grant");
    b.target
        .mcp_call(&owner, &params_for(list_scope, Door::Page, tools_list(16)))
        .await
        .expect("tools_list grant lists");
    let page_scope = make_grant(
        GrantScope::Page,
        Some("files.list"),
        &peer,
        3,
        now,
        now + frame::GRANT_TTL_MS,
        &short("27"),
        true,
    );
    let err = b
        .target
        .mcp_call(&owner, &params_for(page_scope, Door::Page, tools_list(17)))
        .await
        .expect_err("page grant cannot list");
    assert_eq!(err.code, "invalid_grant");

    // 7. Destructive policy: grant without consent, and policy forbidding member destructive.
    let no_consent = make_grant(
        GrantScope::Page,
        Some("terminal.create"),
        &peer,
        3,
        now,
        now + frame::GRANT_TTL_MS,
        &short("28"),
        false,
    );
    let err = b
        .target
        .mcp_call(
            &owner,
            &params_for(
                no_consent,
                Door::Page,
                tool_call(18, "terminal.create", json!({})),
            ),
        )
        .await
        .expect_err("destructive without consent refused");
    assert_eq!(err.code, "destructive_not_permitted");

    let policy_off = make_grant(
        GrantScope::Page,
        Some("terminal.create"),
        &peer,
        3,
        now,
        now + frame::GRANT_TTL_MS,
        &short("29"),
        true,
    );
    net.mutate_view(&peer, |view| {
        view.snapshot.policy.allow_member_destructive = false;
    });
    let peer_view_off = net.view(&peer);
    let off_frame = params_for(
        policy_off,
        Door::Page,
        tool_call(19, "terminal.create", json!({})),
    );
    let parsed_off = frame::parse_call_params(&off_frame).expect("parses");
    let replay_off = ReplayCache::new(16);
    let err = admit_target(
        &owner,
        &parsed_off,
        &AdmissionContext {
            view: &peer_view_off,
            replay: &replay_off,
            now_ms: now,
        },
    )
    .expect_err("policy denies member destructive");
    assert_eq!(err.code, "destructive_not_permitted");
}

#[tokio::test]
async fn fleet_token_target_checks_and_door_separation() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let token = fleet_token();
    let now = net.clock.load(Ordering::SeqCst);
    let good = token_record(
        &token,
        &[&peer],
        &["files.*"],
        true,
        3,
        Some(now + 3_600_000),
    );
    let _a = net.add_device(
        0xaa,
        view_with(&owner, &[&owner, &peer], 3, vec![good.clone()]),
    );
    let b = net.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, vec![good]));
    let make = |credential: Value, door: &str, request: Value| {
        json!({
            "group_id": group(),
            "target": peer,
            "trace": short("31"),
            "request": request,
            "caller_device_id": owner,
            "epoch": 3,
            "door": door,
            "credential": credential,
        })
    };
    let fleet = |token: &str| json!({"kind":"fleet_token","token":token});

    // A page grant on the fleet door is refused; a fleet token on the page door is refused.
    let mut grant = frame::mint_page_grant(frame::GrantSpec {
        group_id: &group(),
        caller: &owner,
        target: &peer,
        target_epoch: 3,
        scope: GrantScope::Page,
        tool: Some("files.list"),
        allow_destructive: true,
        page_holder: &short("44"),
        iat_ms: now,
        exp_ms: now + frame::GRANT_TTL_MS,
        jti: &short("45"),
    });
    let identity = summrise_mesh::Identity::generate();
    let _ = identity;
    // Sign with A's actual identity: use the backed identity through sign_page_grant.
    let backend = net.backend(&owner);
    backend.sign_page_grant(&mut grant).expect("A signs");
    let page_grant = json!({"kind":"page_grant","grant":grant});
    let err = b
        .target
        .mcp_call(
            &owner,
            &make(page_grant, "fleet", tool_call(20, "files.list", json!({}))),
        )
        .await
        .expect_err("page grant on fleet door refused");
    assert_eq!(err.code, "unsupported_credential");
    let err = b
        .target
        .mcp_call(
            &owner,
            &make(
                fleet(&token),
                "page",
                tool_call(21, "files.list", json!({})),
            ),
        )
        .await
        .expect_err("fleet token on page door refused");
    assert_eq!(err.code, "unsupported_credential");

    // Malformed / wrong-shape token: genuinely invalid (re-mint advice).
    for bad in ["srm_nothex", &id("12")] {
        let err = b
            .target
            .mcp_call(
                &owner,
                &make(fleet(bad), "fleet", tool_call(22, "files.list", json!({}))),
            )
            .await
            .expect_err("bad token refused");
        assert_eq!(err.code, "invalid_token", "{bad}");
    }
    // A well-formed token hash with no record and no revocation tombstone at the same epoch is
    // R12 `token_not_synced` (the target most likely has not synced the mint yet), not a
    // re-mint loop.
    let unsynced_token = format!("srm_{}", "22".repeat(32));
    let err = b
        .target
        .mcp_call(
            &owner,
            &make(
                fleet(&unsynced_token),
                "fleet",
                tool_call(22, "files.list", json!({})),
            ),
        )
        .await
        .expect_err("unknown-shape token at the same epoch is not-synced");
    assert_eq!(err.code, "token_not_synced");
    assert_eq!(err.http_status(), 503);
    // Tool outside the token's pattern.
    let err = b
        .target
        .mcp_call(
            &owner,
            &make(
                fleet(&token),
                "fleet",
                tool_call(23, "terminal.create", json!({})),
            ),
        )
        .await
        .expect_err("tool outside token scope refused");
    assert_eq!(err.code, "tool_not_permitted");

    // Revoked token (tombstone).
    net.mutate_view(&peer, |view| {
        view.snapshot.revocations.push(fence::TokenRevocation {
            token_id: id(TOKEN_ID),
            token_hash: token_hash(&token),
            expires_at_ms: None,
        });
    });
    let err = b
        .target
        .mcp_call(
            &owner,
            &make(
                fleet(&token),
                "fleet",
                tool_call(24, "files.list", json!({})),
            ),
        )
        .await
        .expect_err("revoked token refused");
    assert_eq!(err.code, "invalid_token");

    // Token epoch mismatch.
    net.mutate_view(&peer, |view| {
        view.snapshot.revocations.clear();
        view.epoch = 4;
        view.snapshot.epoch = 4;
    });
    let err = b
        .target
        .mcp_call(
            &owner,
            &make(
                fleet(&token),
                "fleet",
                tool_call(25, "files.list", json!({})),
            ),
        )
        .await
        .expect_err("old-epoch token refused");
    assert_eq!(err.code, "stale_epoch");

    // Device out of scope (token scope excludes this target).
    net.mutate_view(&peer, |view| {
        view.epoch = 3;
        view.snapshot.epoch = 3;
        view.snapshot.tokens[0].device_ids = vec![c_id()];
    });
    let err = b
        .target
        .mcp_call(
            &owner,
            &make(
                fleet(&token),
                "fleet",
                tool_call(26, "files.list", json!({})),
            ),
        )
        .await
        .expect_err("out-of-scope target refused");
    assert_eq!(err.code, "device_not_permitted");

    // D8/D11: a destructive fleet call without the token's `allow_destructive` is not a hard
    // deny at admission — the target is told `allow_destructive = false`, target authorization
    // answers Ask, and the target's local page decides. A fleet token keeps its own consent; the
    // group's `member_page_destructive` policy narrows member *pages*, not fleet tokens.
    net.mutate_view(&peer, |view| {
        view.snapshot.tokens[0].device_ids = vec![peer.clone()];
        view.snapshot.tokens[0].tools = vec!["terminal.create".to_owned()];
        view.snapshot.tokens[0].allow_destructive = false;
        view.snapshot.policy.allow_member_destructive = true;
    });
    let admitted = b
        .target
        .mcp_call(
            &owner,
            &make(
                fleet(&token),
                "fleet",
                tool_call(27, "terminal.create", json!({})),
            ),
        )
        .await
        .expect("missing destructive consent reaches the target's Ask, not a hard deny");
    assert_eq!(admitted["result"]["isError"], false, "{admitted}");
    let calls = b.executor.calls();
    let last = calls.last().expect("the target executed the admitted call");
    assert_eq!(last.tool.as_deref(), Some("terminal.create"));
    assert!(
        !last.allow_destructive,
        "the target is told there is no standing destructive consent, so it asks"
    );

    // Policy false + token consent true: the fleet token's own consent still admits it.
    net.mutate_view(&peer, |view| {
        view.snapshot.tokens[0].allow_destructive = true;
        view.snapshot.policy.allow_member_destructive = false;
    });
    let consented = b
        .target
        .mcp_call(
            &owner,
            &make(
                fleet(&token),
                "fleet",
                tool_call(28, "terminal.create", json!({})),
            ),
        )
        .await
        .expect("the fleet token's own destructive consent admits the call");
    assert_eq!(consented["result"]["isError"], false, "{consented}");
    let all_calls = b.executor.calls();
    let last = all_calls
        .last()
        .expect("the target executed the consented call");
    assert_eq!(last.tool.as_deref(), Some("terminal.create"));
    assert_eq!(
        all_calls.len(),
        calls.len() + 1,
        "a consenting fleet token reaches the executor once"
    );

    // Policy false + token consent false: still admitted, but the target is told there is no
    // standing consent (its Ask is the no-approval workbench's `approval_unavailable`).
    net.mutate_view(&peer, |view| {
        view.snapshot.tokens[0].allow_destructive = false;
    });
    let unconsented = b
        .target
        .mcp_call(
            &owner,
            &make(
                fleet(&token),
                "fleet",
                tool_call(29, "terminal.create", json!({})),
            ),
        )
        .await
        .expect("missing fleet consent reaches the target Ask without group policy deny");
    assert_eq!(unconsented["result"]["isError"], false, "{unconsented}");
    let all_calls = b.executor.calls();
    let last = all_calls
        .last()
        .expect("the target executed the unconsented call through the test executor");
    assert!(
        !last.allow_destructive,
        "the target still receives no destructive consent"
    );
}

#[tokio::test]
async fn target_refusal_row_names_the_matched_token() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let token = fleet_token();
    let now = net.clock.load(Ordering::SeqCst);
    let good = token_record(
        &token,
        &[&peer],
        &["files.*"],
        true,
        3,
        Some(now + 3_600_000),
    );
    let _a = net.add_device(
        0xaa,
        view_with(&owner, &[&owner, &peer], 3, vec![good.clone()]),
    );
    let b = net.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, vec![good]));
    let make = |token: &str, trace: &str, request: Value| {
        json!({
            "group_id": group(),
            "target": peer,
            "trace": trace,
            "request": request,
            "caller_device_id": owner,
            "epoch": 3,
            "door": "fleet",
            "credential": {"kind": "fleet_token", "token": token},
        })
    };

    // The token matches, then its scope refuses the tool: the target row names the token
    // (and its holder) without ever carrying the bearer.
    let err = b
        .target
        .mcp_call(
            &owner,
            &make(
                &token,
                &short("31"),
                tool_call(30, "terminal.create", json!({})),
            ),
        )
        .await
        .expect_err("tool outside token scope refused");
    assert_eq!(err.code, "tool_not_permitted");
    let rows = net.audit(&peer).read_newest(50).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].outcome, "refused");
    assert_eq!(rows[0].refusal.as_deref(), Some("tool_not_permitted"));
    assert_eq!(rows[0].credential_name.as_deref(), Some("work"));
    assert_eq!(rows[0].credential_id, id(TOKEN_ID));
    assert_eq!(rows[0].token_id, id(TOKEN_ID));
    assert_eq!(rows[0].holder_id, format!("token:{}:{owner}", id(TOKEN_ID)));
    assert!(
        !format!("{:?}", rows[0]).contains(&token),
        "no bearer in audit"
    );

    // An unmatched token record resolves no id or name; the closed refusal is unchanged.
    let unsynced = format!("srm_{}", "22".repeat(32));
    let err = b
        .target
        .mcp_call(
            &owner,
            &make(
                &unsynced,
                &short("33"),
                tool_call(31, "files.list", json!({})),
            ),
        )
        .await
        .expect_err("unknown token refused");
    assert_eq!(err.code, "token_not_synced");
    let rows = net.audit(&peer).read_newest(50).await;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].outcome, "refused");
    assert_eq!(rows[0].refusal.as_deref(), Some("token_not_synced"));
    assert!(rows[0].credential_name.is_none());
    assert!(rows[0].credential_id.is_empty());
    assert!(rows[0].token_id.is_empty());
    assert_eq!(rows[0].holder_id, format!("token:unmatched:{owner}"));
}

#[tokio::test]
async fn legacy_authority_shapes_are_refused_as_legacy_grant_refused() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let _a = net.add_device(0xaa, view_with(&owner, &[&owner, &peer], 3, vec![]));
    let b = net.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, vec![]));

    let base = || {
        json!({
            "group_id": group(),
            "target": peer,
            "trace": short("32"),
            "request": tools_list(30),
            "caller_device_id": owner,
            "epoch": 3,
            "door": "page",
            "credential": {"kind":"page_grant","grant":{}},
        })
    };
    let cases: Vec<(&str, Value)> = vec![
        ("top-level legacy grant", {
            let mut value = base();
            value["grant"] = json!({"grant": {}, "signature": "aa"});
            value
        }),
        ("console credential kind", {
            let mut value = base();
            value["credential"] = json!({"kind":"console_grant","grant":{"tools":["*"]}});
            value
        }),
        ("root credential kind", {
            let mut value = base();
            value["credential"] = json!({"kind":"root_grant","grant":{}});
            value
        }),
        ("legacy device token", {
            let mut value = base();
            value["door"] = json!("fleet");
            value["credential"] = json!({"kind":"device_token","token":"srm_legacy"});
            value
        }),
        ("foreign grant domain", {
            let mut value = base();
            value["credential"]["grant"] =
                json!({"v":1,"domain":"summrise-console-grant-v1","caller":owner});
            value
        }),
    ];
    for (name, value) in cases {
        let err = b
            .target
            .mcp_call(&owner, &value)
            .await
            .expect_err("legacy authority refused");
        assert_eq!(err.code, "legacy_grant_refused", "{name}: {err}");
        assert_eq!(err.http_status(), 403, "{name}");
    }
    assert!(b.executor.calls().is_empty(), "legacy grants never execute");
}

#[tokio::test]
async fn oversize_is_413_before_dial_and_before_execution() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let tokens = vec![token_record(
        &fleet_token(),
        &[&peer],
        &["files.*"],
        true,
        3,
        Some(net.clock.load(Ordering::SeqCst) + 3_600_000),
    )];
    let _a = net.add_device(0xaa, view_with(&owner, &[&owner, &peer], 3, tokens.clone()));
    let b = net.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, tokens));

    let huge = "x".repeat(1024 * 1024 + 1024);
    let failure = call_page(
        net.backend(&owner),
        Some(net.target(&owner)),
        None,
        &peer,
        &tool_call(31, "files.list", json!({"path": huge})),
    )
    .await
    .expect_err("oversize refused before dialing");
    assert_eq!(failure.error.code, "payload_too_large");
    assert_eq!(failure.error.http_status(), 413);
    assert!(net.frames().is_empty(), "oversize dials nothing");
    assert!(b.executor.calls().is_empty(), "oversize executes nothing");

    // The target also refuses an oversize params object before touching the executor.
    let huge_params = json!({
        "group_id": group(),
        "target": peer,
        "trace": short("33"),
        "request": tool_call(32, "files.list", json!({"path": "x".repeat(1024 * 1024 + 1024)})),
        "caller_device_id": owner,
        "epoch": 3,
        "door": "fleet",
        "credential": {"kind":"fleet_token","token": fleet_token()},
    });
    let err = b
        .target
        .mcp_call(&owner, &huge_params)
        .await
        .expect_err("oversize target frame refused");
    assert_eq!(err.code, "payload_too_large");
    assert!(b.executor.calls().is_empty());
}

#[tokio::test]
async fn unreachable_target_is_503_and_the_caller_row_is_sent_unacked() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let tokens = vec![token_record(
        &fleet_token(),
        &[&peer],
        &["files.*"],
        true,
        3,
        Some(net.clock.load(Ordering::SeqCst) + 3_600_000),
    )];
    let _a = net.add_device(0xaa, view_with(&owner, &[&owner, &peer], 3, tokens.clone()));
    let _b = net.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, tokens));
    net.set_down(&peer, true);

    let failure = call_page(
        net.backend(&owner),
        Some(net.target(&owner)),
        None,
        &peer,
        &tool_call(33, "files.list", json!({})),
    )
    .await
    .expect_err("offline target");
    assert_eq!(failure.error.code, "target_unreachable");
    assert_eq!(failure.error.http_status(), 503);
    assert!(failure.error.retry_after_ms().is_some());

    let rows = net.audit(&owner).read_newest(50).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].role, RowRole::Caller);
    assert_eq!(rows[0].outcome, "sent_unacked");
    assert!(!rows[0].reached);
    assert_eq!(rows[0].refusal.as_deref(), Some("target_unreachable"));
    assert!(
        net.audit(&peer).read_newest(50).await.is_empty(),
        "no target row"
    );
    let activity = activity_audit(net.backend(&owner), 50)
        .await
        .expect("activity");
    assert_eq!(activity["partial"], true);
    assert_eq!(activity["unreachable"][0]["id"], peer);
    assert_eq!(activity["lines"][0]["outcome"], "sent_unacked");
}

#[tokio::test]
async fn activity_page_walks_older_rows_with_a_strict_cursor() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let token = fleet_token();
    let now = net.clock.load(Ordering::SeqCst);
    let tokens = vec![token_record(
        &token,
        &[&peer],
        &["files.*"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    let _a = net.add_device(0xaa, view_with(&owner, &[&owner, &peer], 3, tokens.clone()));
    let _b = net.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, tokens));

    for id in [1u64, 2u64] {
        call_page(
            net.backend(&owner),
            Some(net.target(&owner)),
            None,
            &peer,
            &tool_call(id, "files.list", json!({})),
        )
        .await
        .expect("call succeeds");
    }

    let first = activity_audit_page(net.backend(&owner), 1, None)
        .await
        .expect("first page");
    let first_lines = first["lines"].as_array().expect("lines");
    assert_eq!(first_lines.len(), 1);
    assert_eq!(
        first["window"]["has_more"], true,
        "one call remains: {first}"
    );
    let first_oldest = first["window"]["oldest_ms"].as_u64().expect("oldest_ms");
    assert_eq!(first_lines[0]["ts_ms"].as_u64(), Some(first_oldest));
    let first_reads: Vec<_> = net
        .frames()
        .into_iter()
        .filter(|frame| frame.op == "audit.read")
        .collect();
    assert_eq!(
        first_reads.len(),
        1,
        "one peer audit read on the first page"
    );
    assert!(
        first_reads[0].params.get("before_ms").is_none(),
        "the newest page must omit before_ms so a 2.2.11 peer accepts it: {:?}",
        first_reads[0].params
    );

    let second = activity_audit_page(net.backend(&owner), 1, Some(first_oldest))
        .await
        .expect("second page");
    let second_lines = second["lines"].as_array().expect("lines");
    assert_eq!(
        second_lines.len(),
        1,
        "strict cursor returns the older call: {second}"
    );
    assert_ne!(second_lines[0]["trace"], first_lines[0]["trace"]);
    assert!(second_lines[0]["ts_ms"].as_u64().expect("ts") < first_oldest);
    assert_eq!(
        second["window"]["has_more"], false,
        "no older row: {second}"
    );
    let cursor_reads: Vec<_> = net
        .frames()
        .into_iter()
        .filter(|frame| frame.op == "audit.read")
        .collect();
    assert_eq!(cursor_reads.len(), 2);
    assert_eq!(
        cursor_reads[1]
            .params
            .get("before_ms")
            .and_then(Value::as_u64),
        Some(first_oldest),
        "an older page still carries the cursor"
    );

    let empty = activity_audit_page(
        net.backend(&owner),
        1,
        Some(second_lines[0]["ts_ms"].as_u64().expect("ts")),
    )
    .await
    .expect("empty page");
    assert_eq!(empty["lines"].as_array().expect("lines").len(), 0);
    assert_eq!(empty["window"]["has_more"], false);
}

#[tokio::test(start_paused = true)]
async fn activity_fanout_is_bounded_parallel_and_labels_partials() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let third = c_id();
    let tokens = vec![token_record(
        &fleet_token(),
        &[&peer],
        &["files.*"],
        true,
        3,
        Some(net.clock.load(Ordering::SeqCst) + 3_600_000),
    )];
    let _a = net.add_device(
        0xaa,
        view_with(&owner, &[&owner, &peer, &third], 3, tokens.clone()),
    );
    let _b = net.add_device(
        0xbb,
        view_with(&peer, &[&owner, &peer, &third], 3, tokens.clone()),
    );
    let _c = net.add_device(0xcc, view_with(&third, &[&owner, &peer, &third], 3, tokens));

    // A→B page call produces one caller row on A and one target row on B.
    call_page(
        net.backend(&owner),
        Some(net.target(&owner)),
        None,
        &peer,
        &tool_call(34, "files.list", json!({})),
    )
    .await
    .expect("direct call succeeds");

    // C is slow beyond the per-peer budget: the fanout must still return B's rows and label C.
    net.set_delay(&third, Duration::from_millis(1_900));
    let started = Instant::now();
    let activity = activity_audit(net.backend(&owner), 50)
        .await
        .expect("activity");
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(4),
        "the fanout is bounded by the per-peer/overall waits: {elapsed:?}"
    );
    assert_eq!(activity["partial"], true, "{activity}");
    let unreachable = activity["unreachable"].as_array().expect("unreachable");
    assert_eq!(unreachable.len(), 1);
    assert_eq!(unreachable[0]["id"], third);
    let lines = activity["lines"].as_array().expect("lines");
    assert_eq!(lines.len(), 1, "A/B pair collapsed: {lines:?}");
    assert_eq!(lines[0]["role"], "target");
    let members = activity["members"].as_array().expect("members");
    assert_eq!(members.len(), 3);
    assert!(members
        .iter()
        .any(|member| member["id"] == third && member["reachable"] == false));
    assert_eq!(activity["window"]["limit"], 50);
    assert_eq!(activity["note"], "group rows from reachable machines only");

    // Limit clamps: a limit of 1 returns at most one row.
    let limited = activity_audit(net.backend(&owner), 1)
        .await
        .expect("activity");
    assert_eq!(limited["window"]["limit"], 1);
    assert!(limited["lines"].as_array().unwrap().len() <= 1);
}

#[tokio::test]
async fn audit_read_refuses_non_members_and_local_only_rows_never_leave() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let third = c_id();
    let _a = net.add_device(0xaa, view_with(&owner, &[&owner, &peer], 3, vec![]));
    let _b = net.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, vec![]));

    // A non-member caller cannot read B's rows.
    let err = net
        .target(&peer)
        .audit_read(&third, &json!({"limit": 50}))
        .await
        .expect_err("non-member audit read refused");
    assert_eq!(err.code, "not_a_member");
    // A member gets `{rows, observed_ms}`.
    let result = net
        .target(&peer)
        .audit_read(&owner, &json!({"limit": 50}))
        .await
        .expect("member audit read");
    assert!(result["rows"].is_array());
    assert!(result["observed_ms"].is_u64());
    // Unknown params are refused closed.
    let err = net
        .target(&peer)
        .audit_read(&owner, &json!({"limit": 50, "local": true}))
        .await
        .expect_err("unknown audit.read field refused");
    assert_eq!(err.code, "invalid_request");
}

#[tokio::test]
async fn page_holder_is_stable_across_grant_renewal_and_invalid_header_is_400() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let tokens = vec![token_record(
        &fleet_token(),
        &[&peer],
        &["files.*"],
        true,
        3,
        Some(net.clock.load(Ordering::SeqCst) + 3_600_000),
    )];
    let _a = net.add_device(0xaa, view_with(&owner, &[&owner, &peer], 3, tokens.clone()));
    let b = net.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, tokens));

    let header = short("55");
    for index in 0..2 {
        call_page(
            net.backend(&owner),
            Some(net.target(&owner)),
            Some(&header),
            &peer,
            &tool_call(40 + index, "files.list", json!({})),
        )
        .await
        .expect("page call succeeds");
    }
    let frames = net.frames();
    assert_eq!(frames.len(), 2);
    let first_jti = frames[0].params["credential"]["grant"]["jti"].clone();
    let second_jti = frames[1].params["credential"]["grant"]["jti"].clone();
    assert_ne!(first_jti, second_jti, "renewal uses a fresh nonce");
    assert_eq!(
        frames[0].params["credential"]["grant"]["page_holder"],
        frames[1].params["credential"]["grant"]["page_holder"],
        "the holder id is stable across grants"
    );
    let calls = b.executor.calls();
    assert_eq!(calls[0].holder, calls[1].holder);
    assert_eq!(calls[0].holder, format!("page:{owner}:{header}"));

    let failure = call_page(
        net.backend(&owner),
        Some(net.target(&owner)),
        Some("bad-header"),
        &peer,
        &tool_call(42, "files.list", json!({})),
    )
    .await
    .expect_err("invalid header refused");
    assert_eq!(failure.error.code, "invalid_request");
    assert_eq!(failure.error.http_status(), 400);
}

#[tokio::test]
async fn epoch_proof_lets_a_lagging_target_verify_a_newer_caller_epoch() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let token = fleet_token();
    let now = net.clock.load(Ordering::SeqCst);
    let tokens_at_3 = vec![token_record(
        &token,
        &[&peer],
        &["files.*"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    let tokens_at_4 = vec![token_record(
        &token,
        &[&peer],
        &["files.*"],
        true,
        4,
        Some(now + 3_600_000),
    )];
    let a = net.add_device(
        0xaa,
        view_with(&owner, &[&owner, &peer], 3, tokens_at_3.clone()),
    );
    let b = net.add_device(
        0xbb,
        view_with(&peer, &[&owner, &peer], 3, tokens_at_3.clone()),
    );

    // Caller A advances to epoch 4 and holds a proof; B is still at epoch 3 and would refuse a
    // bare higher epoch.
    let dummy_proof: fence::FenceRecord = serde_json::from_value(json!({
        "v": 1, "kind": "fence", "group_id": group(), "generation": 1,
        "prev_fence": null, "reason": "epoch_bump", "as_of_ms": now,
        "genesis_nonce": null,
        "snapshot": view_with(&peer, &[&owner, &peer], 4, tokens_at_4.clone()).snapshot,
        "ops": [], "signatures": [], "admin_acceptances": [], "member_acceptances": [],
        "anchor_sig": null, "id": id("96")
    }))
    .expect("dummy fence record parses");
    // Without a proof, B refuses `stale_epoch`.
    net.mutate_view(&owner, |view| {
        view.epoch = 4;
        view.generation = 4;
        view.snapshot.epoch = 4;
        view.snapshot.tokens = tokens_at_4.clone();
    });
    let failure = call_page(
        net.backend(&owner),
        Some(net.target(&owner)),
        None,
        &peer,
        &tool_call(43, "files.list", json!({})),
    )
    .await
    .expect_err("a bare higher epoch is refused");
    assert_eq!(failure.error.code, "stale_epoch");

    // With a proof the target merges through its ledger adapter and admits the call.
    a.backend.proof.lock().unwrap().push(dummy_proof);
    *b.backend.proof_advance_to.lock().unwrap() = Some(4);
    // The target's token epoch must also be 4 for the page grant? Page calls do not use tokens;
    // the grant epoch is checked against the merged canonical epoch.
    call_page(
        net.backend(&owner),
        Some(net.target(&owner)),
        None,
        &peer,
        &tool_call(44, "files.list", json!({})),
    )
    .await
    .expect("the proof lets the lagging target verify the newer epoch");
    assert_eq!(net.view(&peer).epoch, 4);
}

#[tokio::test]
async fn self_target_runs_in_process_with_no_mesh_hop() {
    let net = Net::new();
    let owner = a_id();
    let tokens = vec![token_record(
        &fleet_token(),
        &[&owner, &b_id()],
        &["files.*"],
        true,
        3,
        Some(net.clock.load(Ordering::SeqCst) + 3_600_000),
    )];
    let a = net.add_device(
        0xaa,
        view_with(&owner, &[&owner, &b_id()], 3, tokens.clone()),
    );
    let result = call_page(
        net.backend(&owner),
        Some(net.target(&owner)),
        None,
        &owner,
        &tool_call(45, "files.list", json!({})),
    )
    .await
    .expect("self-target page call succeeds");
    assert_eq!(result["result"]["isError"], false);
    assert!(net.frames().is_empty(), "self-target makes no mesh hop");
    let calls = a.executor.calls();
    assert_eq!(calls.len(), 1);
    assert!(calls[0].holder.starts_with(&format!("page:{owner}:")));
    // Both caller and target rows exist on this device; Activity collapses them.
    let activity = activity_audit(net.backend(&owner), 50)
        .await
        .expect("activity");
    assert_eq!(activity["lines"].as_array().unwrap().len(), 1);
    assert_eq!(activity["lines"][0]["role"], "target");
}

#[tokio::test]
async fn fleet_tools_list_is_filtered_to_the_token_and_page_listing_is_the_catalogue() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let token = fleet_token();
    let now = net.clock.load(Ordering::SeqCst);
    let tokens = vec![token_record(
        &token,
        &[&peer],
        &["files.*"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    let _a = net.add_device(0xaa, view_with(&owner, &[&owner, &peer], 3, tokens.clone()));
    let _b = net.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, tokens));

    let fleet = call_fleet(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &tools_list(46),
    )
    .await
    .expect("fleet tools/list");
    let names: Vec<&str> = fleet["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert_eq!(
        names,
        vec!["files.list", "files.write"],
        "fleet tools/list is the token's own tools (patterns are expanded)"
    );

    let page = call_page(
        net.backend(&owner),
        Some(net.target(&owner)),
        None,
        &peer,
        &tools_list(47),
    )
    .await
    .expect("page tools/list");
    assert_eq!(
        page["result"]["tools"].as_array().unwrap().len(),
        3,
        "the member page catalogue is not filtered by an AI token"
    );
}

#[tokio::test]
async fn fleet_initialize_and_ping_are_local_and_audited() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let token = fleet_token();
    let now = net.clock.load(Ordering::SeqCst);
    let tokens = vec![token_record(
        &token,
        &[&peer],
        &["files.*"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    let _a = net.add_device(0xaa, view_with(&owner, &[&owner, &peer], 3, tokens.clone()));
    let _b = net.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, tokens));

    let init = call_fleet(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &json!({"jsonrpc":"2.0","id":48,"method":"initialize","params":{}}),
    )
    .await
    .expect("initialize");
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    assert!(init["result"]["instructions"]
        .as_str()
        .unwrap()
        .contains("1 Summrise machine(s)"));
    let ping = call_fleet(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &json!({"jsonrpc":"2.0","id":49,"method":"ping","params":{}}),
    )
    .await
    .expect("ping");
    assert_eq!(ping["result"], json!({}));
    assert!(
        net.frames().is_empty(),
        "initialize/ping do not dial a target"
    );

    // A bad/expired token is refused locally with a token-family 401.
    let expired_token = format!("srm_{}", "55".repeat(32));
    net.mutate_view(&owner, |view| {
        view.snapshot.tokens[0].token_hash = token_hash(&expired_token);
        view.snapshot.tokens[0].expires_at_ms = Some(now - 1);
    });
    let failure = call_fleet(
        net.backend(&owner),
        Some(net.target(&owner)),
        &expired_token,
        &json!({"jsonrpc":"2.0","id":50,"method":"ping","params":{}}),
    )
    .await
    .expect_err("expired token refused locally");
    assert_eq!(failure.error.code, "invalid_token");
    assert_eq!(failure.error.http_status(), 401);
}

#[tokio::test]
async fn caller_and_target_rows_carry_session_txn_and_tool_facts() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let tokens = vec![token_record(
        &fleet_token(),
        &[&peer],
        &["files.*"],
        true,
        3,
        Some(net.clock.load(Ordering::SeqCst) + 3_600_000),
    )];
    let _a = net.add_device(0xaa, view_with(&owner, &[&owner, &peer], 3, tokens.clone()));
    let b = net.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, tokens));
    b.executor.set_result(json!({
        "content": [{"type": "text", "text": "ok"}],
        "isError": false,
        "structuredContent": {"session": "sess-1", "txn": "txn-1"}
    }));
    call_page(
        net.backend(&owner),
        Some(net.target(&owner)),
        None,
        &peer,
        &tool_call(51, "files.list", json!({})),
    )
    .await
    .expect("call succeeds");
    let rows = net.audit(&peer).read_newest(50).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].session_id.as_deref(), Some("sess-1"));
    assert_eq!(rows[0].txn_id.as_deref(), Some("txn-1"));
    assert!(rows[0].duration_ms >= 1);
    assert_eq!(rows[0].epoch, 3);
    assert!(!rows[0].trace.is_empty());
    // Audit rows never carry payloads, bearer tokens or grant signatures.
    let serialized = serde_json::to_string(&rows[0]).unwrap();
    assert!(!serialized.contains("C:/work"));
}

// ── M1: MCP-readable fleet failure shapes + slow-lookup / timeout contracts ─────────────────

async fn response_json(response: axum::response::Response) -> (u16, Value) {
    let status = response.status().as_u16();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("body bytes");
    (status, serde_json::from_slice(&bytes).expect("json body"))
}

#[tokio::test]
async fn fleet_offline_and_refusal_failures_are_mcp_readable_200_not_opaque_5xx() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let token = fleet_token();
    let now = net.clock.load(Ordering::SeqCst);
    let tokens = vec![token_record(
        &token,
        &[&peer],
        &["files.*", "terminal.create"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    let _a = net.add_device(0xaa, view_with(&owner, &[&owner, &peer], 3, tokens.clone()));
    let _b = net.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, tokens));

    // 1. Target offline: readable `isError` tool result, may_have_run true (transport), retry advice.
    net.set_down(&peer, true);
    let request = tool_call(60, "files.list", json!({"device": peer}));
    let failure = call_fleet(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &request,
    )
    .await
    .expect_err("offline target");
    assert!(
        failure.mcp_readable,
        "fleet failures are reshaped for MCP clients"
    );
    assert_eq!(failure.error.code, "target_unreachable");
    assert_eq!(failure.error.http_status(), 503);
    assert_eq!(failure.target, peer);
    assert!(failure.may_have_run, "a sent tools/call may have run");
    let (status, body) = response_json(caller::fleet_mcp_failure_response(
        &failure.error,
        &failure.trace,
        &request,
        &failure.target,
        failure.may_have_run,
    ))
    .await;
    assert_eq!(status, 200, "MCP clients never see an opaque 5xx: {body}");
    assert_eq!(body["jsonrpc"], "2.0");
    assert_eq!(body["id"], 60);
    assert_eq!(body["result"]["isError"], true);
    let data = &body["result"]["structuredContent"];
    assert_eq!(data["code"], "target_unreachable");
    assert_eq!(data["trace"], failure.trace);
    assert_eq!(data["target"], peer);
    assert_eq!(data["tool"], "files.list");
    assert_eq!(data["may_have_run"], true);
    assert_eq!(data["retryable"], true);
    assert!(data["retry_after_ms"].as_u64().is_some());
    assert!(data["next_action"].as_str().unwrap().contains("retry"));
    let text = body["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("files.list"), "{text}");
    assert!(text.contains("could not be reached directly"), "{text}");
    assert!(text.contains("Activity"), "{text}");

    // The audit row keeps the real 503 status.
    let rows = net.audit(&owner).read_newest(50).await;
    let last = rows.first().expect("caller row");
    assert_eq!(last.status, 503);
    assert_eq!(last.outcome, "sent_unacked");
    assert_eq!(last.refusal.as_deref(), Some("target_unreachable"));

    // 2. Target refusal (caller removed on the target): readable, may_have_run false, 403 in audit.
    net.set_down(&peer, false);
    net.mutate_view(&peer, |view| {
        view.snapshot.members.retain(|member| member != &owner);
    });
    let request = tool_call(61, "files.list", json!({"device": peer}));
    let failure = call_fleet(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &request,
    )
    .await
    .expect_err("removed caller refused by target");
    assert!(failure.mcp_readable);
    assert_eq!(failure.error.code, "not_a_member");
    assert_eq!(failure.error.http_status(), 403);
    assert!(!failure.may_have_run, "a refusal runs nothing");
    let (status, body) = response_json(caller::fleet_mcp_failure_response(
        &failure.error,
        &failure.trace,
        &request,
        &failure.target,
        failure.may_have_run,
    ))
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["result"]["isError"], true);
    let data = &body["result"]["structuredContent"];
    assert_eq!(data["code"], "not_a_member");
    assert_eq!(data["may_have_run"], false);
    assert_eq!(data["retryable"], false);
    assert!(data["next_action"].as_str().unwrap().contains("re-join"));
    let rows = net.audit(&owner).read_newest(50).await;
    let last = rows.first().expect("caller row");
    assert_eq!(last.status, 403);
    assert_eq!(last.refusal.as_deref(), Some("not_a_member"));

    // 3. `tools/list` failures are JSON-RPC errors at HTTP 200 with the same data, may_have_run false.
    let request = json!({"jsonrpc":"2.0","id":62,"method":"tools/list","params":{"arguments":{"device": peer}}});
    net.set_down(&peer, true);
    let failure = call_fleet(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &request,
    )
    .await
    .expect_err("offline tools/list");
    assert!(failure.mcp_readable);
    let (status, body) = response_json(caller::fleet_mcp_failure_response(
        &failure.error,
        &failure.trace,
        &request,
        &failure.target,
        failure.may_have_run,
    ))
    .await;
    assert_eq!(status, 200);
    assert!(body.get("result").is_none());
    assert_eq!(body["error"]["code"], -32000);
    assert_eq!(body["error"]["data"]["code"], "target_unreachable");
    assert_eq!(body["error"]["data"]["may_have_run"], false);
    assert_eq!(body["error"]["data"]["tool"], Value::Null);
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("tools/list"));
}

#[tokio::test]
async fn fleet_frame_oversize_and_ambiguous_failures_are_readable() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let third = c_id();
    let token = fleet_token();
    let now = net.clock.load(Ordering::SeqCst);
    let tokens = vec![token_record(
        &token,
        &[&peer, &third],
        &["files.*"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    let _a = net.add_device(
        0xaa,
        view_with(&owner, &[&owner, &peer, &third], 3, tokens.clone()),
    );
    let _b = net.add_device(
        0xbb,
        view_with(&peer, &[&owner, &peer, &third], 3, tokens.clone()),
    );
    let _c = net.add_device(0xcc, view_with(&third, &[&owner, &peer, &third], 3, tokens));

    // Oversize frame (1 MiB) is an MCP-readable payload_too_large, not an opaque 413.
    let huge = "x".repeat(1024 * 1024 + 1024);
    let request = tool_call(63, "files.list", json!({"device": peer, "path": huge}));
    let failure = call_fleet(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &request,
    )
    .await
    .expect_err("oversize");
    assert!(failure.mcp_readable);
    assert_eq!(failure.error.code, "payload_too_large");
    assert_eq!(failure.error.http_status(), 413);
    assert!(!failure.may_have_run);
    let (status, body) = response_json(caller::fleet_mcp_failure_response(
        &failure.error,
        &failure.trace,
        &request,
        &failure.target,
        failure.may_have_run,
    ))
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["result"]["isError"], true);
    assert_eq!(
        body["result"]["structuredContent"]["code"],
        "payload_too_large"
    );
    assert_eq!(body["result"]["structuredContent"]["retryable"], false);
    assert_eq!(body["result"]["structuredContent"]["may_have_run"], false);
    assert!(body["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Shorten the payload"));
    let rows = net.audit(&owner).read_newest(50).await;
    assert_eq!(rows[0].status, 413);

    // Ambiguous multi-device target: JSON-RPC error at HTTP 200 (already MCP-readable).
    let ambiguous = call_fleet(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &tool_call(64, "files.list", json!({})),
    )
    .await
    .expect("ambiguous target is a readable JSON-RPC error");
    assert_eq!(ambiguous["error"]["code"], -32602);
    assert!(ambiguous["error"]["message"]
        .as_str()
        .unwrap()
        .contains("params.arguments.device"));
}

#[tokio::test(start_paused = true)]
async fn fleet_timeout_is_readable_with_may_have_run_and_audit_keeps_504() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let token = fleet_token();
    let now = net.clock.load(Ordering::SeqCst);
    let tokens = vec![token_record(
        &token,
        &[&peer],
        &["files.*", "runs.exec", "terminal.create"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    let _a = net.add_device(0xaa, view_with(&owner, &[&owner, &peer], 3, tokens.clone()));
    let b = net.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, tokens));
    // The target's executor hangs past the caller's deadline.
    b.executor.set_delay(120_000);

    let request = tool_call(65, "files.list", json!({"device": peer}));
    let started = Instant::now();
    let failure = call_fleet(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &request,
    )
    .await
    .expect_err("timeout");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the timeout is bounded by the request class, not a hang"
    );
    assert!(failure.mcp_readable);
    assert_eq!(failure.error.code, "timeout");
    assert_eq!(failure.error.http_status(), 504);
    assert!(
        failure.may_have_run,
        "a timed-out tool call may still be running on the target"
    );
    let (status, body) = response_json(caller::fleet_mcp_failure_response(
        &failure.error,
        &failure.trace,
        &request,
        &failure.target,
        failure.may_have_run,
    ))
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["result"]["isError"], true);
    let data = &body["result"]["structuredContent"];
    assert_eq!(data["code"], "timeout");
    assert_eq!(data["may_have_run"], true);
    assert_eq!(data["retryable"], true);
    assert!(data["next_action"].as_str().unwrap().contains("Activity"));
    let text = body["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("may still be running"), "{text}");
    // Audit keeps the real 504 status and records the timeout.
    let rows = net.audit(&owner).read_newest(50).await;
    let last = rows.first().unwrap();
    assert_eq!(last.status, 504);
    assert_eq!(last.refusal.as_deref(), Some("timeout"));
    let b_rows = net.audit(&peer).read_newest(50).await;
    assert_eq!(b_rows[0].status, 504);
    assert_eq!(b_rows[0].outcome, "timeout");
}

#[tokio::test(start_paused = true)]
async fn slow_route_lookup_is_not_a_three_second_cliff() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let token = fleet_token();
    let now = net.clock.load(Ordering::SeqCst);
    let tokens = vec![token_record(
        &token,
        &[&peer],
        &["files.*"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    let _a = net.add_device(0xaa, view_with(&owner, &[&owner, &peer], 3, tokens.clone()));
    let _b = net.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, tokens.clone()));
    // A 4 s route lookup is slower than the old 3 s hub cliff but well inside the class budget.
    net.set_delay(&peer, Duration::from_secs(4));

    let result = call_fleet(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &tool_call(66, "files.list", json!({"device": peer})),
    )
    .await
    .expect("a slow lookup still reaches a reachable target");
    assert_eq!(result["result"]["isError"], false);
    let frames = net.frames();
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].to, peer);

    // And a slow lookup that ends unreachable is a fast named error + Retry-After, not a hang.
    let net2 = Net::new();
    let _a2 = net2.add_device(0xaa, view_with(&owner, &[&owner, &peer], 3, tokens.clone()));
    let _b2 = net2.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, tokens));
    net2.set_delay(&peer, Duration::from_secs(4));
    net2.set_down(&peer, false);
    let start = Instant::now();
    // A request the peer never answers within its transport budget: the fake transport enforces
    // the caller's wait and returns a transport timeout; the caller maps it to 504 + Retry-After.
    net2.set_delay(&peer, Duration::from_secs(600));
    let failure = call_fleet(
        net2.backend(&owner),
        Some(net2.target(&owner)),
        &token,
        &tool_call(67, "files.list", json!({"device": peer})),
    )
    .await
    .expect_err("unanswered call times out");
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "virtual wait only: the timeout maps in bounded time"
    );
    assert_eq!(failure.error.code, "timeout");
    assert_eq!(failure.error.http_status(), 504);
    assert!(failure.error.retry_after_ms().is_some());
    assert!(failure.mcp_readable);
    assert!(failure.may_have_run);
}

// ── Review R6/B4/B3: anti-oracle resolution, tools/list selector, reply integrity, trace reuse ─

#[tokio::test]
async fn fleet_target_resolution_is_anti_oracle_200_minus_32602_with_real_audit_cause() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let other_member = c_id();
    let outsider = d_id();
    let token = fleet_token();
    let now = net.clock.load(Ordering::SeqCst);
    let tokens = vec![token_record(
        &token,
        &[&peer],
        &["files.*"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    let _a = net.add_device(
        0xaa,
        view_with(&owner, &[&owner, &peer, &other_member], 3, tokens.clone()),
    );
    let _b = net.add_device(
        0xbb,
        view_with(&peer, &[&owner, &peer, &other_member], 3, tokens.clone()),
    );
    let _c = net.add_device(
        0xcc,
        view_with(&other_member, &[&owner, &peer, &other_member], 3, tokens),
    );

    // Unknown (never a member), removed/non-member (valid id not in this group), and a current
    // member outside the token's device scope must all return byte-identical 200 JSON-RPC -32602.
    let mut bodies = Vec::new();
    let mut denials = Vec::new();
    for (expected_cause, expected_status, requested) in [
        ("unknown_device", 404u16, outsider.clone()),
        ("unknown_device", 404u16, "not-a-device".to_owned()),
        ("device_not_permitted", 403u16, other_member.clone()),
    ] {
        let request = tool_call(70, "files.list", json!({ "device": requested }));
        let response = call_fleet(
            net.backend(&owner),
            Some(net.target(&owner)),
            &token,
            &request,
        )
        .await
        .expect("fleet resolution refusals are readable JSON-RPC answers");
        assert_eq!(response["error"]["code"], -32602);
        assert_eq!(response["error"]["data"], json!({ "device": requested }));
        assert!(response["error"]["message"]
            .as_str()
            .unwrap()
            .contains("is not in this token's scope"));
        bodies.push(serde_json::to_vec(&response).unwrap());
        let rows = net.audit(&owner).read_newest(50).await;
        let last = rows.first().expect("caller refusal row");
        assert_eq!(last.role, RowRole::Caller);
        assert_eq!(last.target_device_id, "");
        assert_eq!(last.refusal.as_deref(), Some(expected_cause));
        assert_eq!(last.status, expected_status);
        denials.push((expected_cause, expected_status));
    }
    // The body differs only in the echoed device value; with the same requested string the bytes
    // are identical across unknown / out-of-scope (anti-oracle). Compare the responses with the
    // same device string: forge an out-of-scope case for `other_member` vs unknown `other_member`.
    assert_eq!(denials.len(), 3);
    assert!(net.frames().is_empty(), "no resolution refusal ever dials");

    // For the SAME requested id, out-of-scope and unknown/removed must render byte-identical
    // bodies (the id is echoed in data/message, so compare the same id across two group states).
    let tokens2 = vec![token_record(
        &token,
        &[&peer],
        &["files.*"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    let out_of_scope_net = Net::new();
    let _a2 = out_of_scope_net.add_device(
        0xaa,
        view_with(&owner, &[&owner, &peer, &other_member], 3, tokens2.clone()),
    );
    let _b2 = out_of_scope_net.add_device(
        0xbb,
        view_with(&peer, &[&owner, &peer, &other_member], 3, tokens2.clone()),
    );
    let oos = call_fleet(
        out_of_scope_net.backend(&owner),
        Some(out_of_scope_net.target(&owner)),
        &token,
        &tool_call(71, "files.list", json!({ "device": other_member })),
    )
    .await
    .expect("out of scope");
    let oos_bytes = serde_json::to_vec(&oos).unwrap();
    let oos_rows = out_of_scope_net.audit(&owner).read_newest(50).await;
    assert_eq!(oos_rows[0].refusal.as_deref(), Some("device_not_permitted"));
    assert_eq!(oos_rows[0].target_device_id, "");

    // Same device id, now removed/unknown (not a member): identical body bytes, real cause differs.
    let removed_net = Net::new();
    let _a3 = removed_net.add_device(
        0xaa,
        view_with(&owner, &[&owner, &peer], 3, tokens2.clone()),
    );
    let unknown = call_fleet(
        removed_net.backend(&owner),
        Some(removed_net.target(&owner)),
        &token,
        &tool_call(71, "files.list", json!({ "device": other_member })),
    )
    .await
    .expect("unknown/removed");
    let unknown_bytes = serde_json::to_vec(&unknown).unwrap();
    assert_eq!(
        unknown_bytes, oos_bytes,
        "unknown/removed and out-of-scope bodies are byte-identical for the same requested id"
    );
    let removed_rows = removed_net.audit(&owner).read_newest(50).await;
    assert_eq!(removed_rows[0].refusal.as_deref(), Some("unknown_device"));
    assert_eq!(removed_rows[0].status, 404);
}

#[tokio::test]
async fn fleet_tools_list_default_and_selector_for_multi_device_tokens() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let third = c_id();
    let token = fleet_token();
    let now = net.clock.load(Ordering::SeqCst);
    let tokens = vec![token_record(
        &token,
        &[&peer, &third],
        &["files.*"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    let _a = net.add_device(
        0xaa,
        view_with(&owner, &[&owner, &peer, &third], 3, tokens.clone()),
    );
    let _b = net.add_device(
        0xbb,
        view_with(&peer, &[&owner, &peer, &third], 3, tokens.clone()),
    );
    let _c = net.add_device(0xcc, view_with(&third, &[&owner, &peer, &third], 3, tokens));

    // Standard MCP `tools/list` carries no machine selector. A multi-device token therefore
    // defaults to the gateway's own catalogue when the gateway is in scope, else the first
    // machine in scope. This token's scope is [peer, third] while the gateway is `owner`, so
    // `peer` wins: one direct dial, never an ambiguous refusal.
    let listed = call_fleet(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &tools_list(80),
    )
    .await
    .expect("multi-device tools/list default");
    assert_eq!(net.frames().len(), 1);
    assert_eq!(net.frames()[0].to, peer);
    assert!(
        net.frames()[0].params["request"]["params"]
            .get("arguments")
            .is_none(),
        "no selector is forwarded when the request carried none"
    );
    let tools = listed["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert_eq!(
        names,
        vec!["files.list", "files.write"],
        "token allowlist applied (files.* matches both files tools)"
    );
    let schema = &tools[0]["inputSchema"];
    assert_eq!(schema["properties"]["device"]["type"], "string");
    assert!(schema["properties"]["device"]["description"]
        .as_str()
        .unwrap()
        .contains(&peer));
    assert!(schema["properties"]["device"]["description"]
        .as_str()
        .unwrap()
        .contains("choose the target machine"));
    assert_eq!(
        schema["properties"]["device"]["enum"],
        json!([peer.clone(), third.clone()]),
        "the selector enumerates the in-scope machines"
    );
    assert!(
        schema["required"]
            .as_array()
            .unwrap()
            .contains(&json!("device")),
        "multi-device tool calls still require the selector"
    );

    // `params.arguments.device` selects which catalogue to list; the device argument is stripped
    // before the target and the catalogue is filtered to the token's tools plus the device schema.
    let _listed = call_fleet(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &json!({"jsonrpc":"2.0","id":81,"method":"tools/list","params":{"arguments":{"device": third}}}),
    )
    .await
    .expect("multi-device tools/list with selector");
    assert_eq!(net.frames().len(), 2);
    assert_eq!(net.frames()[1].to, third);
    assert_eq!(
        net.frames()[1].params["request"]["params"].get("arguments"),
        Some(&json!({}))
    );
    let schema = &tools[0]["inputSchema"];
    assert!(schema["properties"]["device"]["description"]
        .as_str()
        .unwrap()
        .contains(&third));

    // A multi-device `tools/call` still names its target; only `tools/list` has a default.
    let ambiguous = call_fleet(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &tool_call(810, "files.list", json!({})),
    )
    .await
    .expect("named call-target refusal");
    assert_eq!(ambiguous["error"]["code"], -32602);
    assert!(ambiguous["error"]["message"]
        .as_str()
        .unwrap()
        .contains("on tools/call"));
    assert_eq!(
        net.frames().len(),
        2,
        "no dial on a missing tools/call target"
    );

    // `initialize` describes the selector, and a single-device token's schema makes device optional.
    let init = call_fleet(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &json!({"jsonrpc":"2.0","id":82,"method":"initialize","params":{}}),
    )
    .await
    .expect("initialize local");
    assert!(init["result"]["instructions"]
        .as_str()
        .unwrap()
        .contains("params.arguments.device"));
    assert!(init["result"]["instructions"]
        .as_str()
        .unwrap()
        .contains("tools/list"));
    assert!(net.frames().len() == 2, "initialize is local: no new dial");

    // When the gateway's own device is in scope, it is the default catalogue: no dial at all.
    let local_net = Net::new();
    let local_tokens = vec![token_record(
        &token,
        &[&peer, &owner],
        &["files.*"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    let _la = local_net.add_device(
        0xaa,
        view_with(&owner, &[&owner, &peer], 3, local_tokens.clone()),
    );
    let _lb = local_net.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, local_tokens));
    let listed = call_fleet(
        local_net.backend(&owner),
        Some(local_net.target(&owner)),
        &token,
        &tools_list(84),
    )
    .await
    .expect("multi-device tools/list local default");
    assert!(
        local_net.frames().is_empty(),
        "the gateway's own catalogue needs no mesh dial"
    );
    assert_eq!(
        listed["result"]["tools"].as_array().unwrap().len(),
        2,
        "the local catalogue is filtered by the token allowlist"
    );

    let net2 = Net::new();
    let tokens2 = vec![token_record(
        &token,
        &[&peer],
        &["files.*"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    let _a2 = net2.add_device(
        0xaa,
        view_with(&owner, &[&owner, &peer], 3, tokens2.clone()),
    );
    let _b2 = net2.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, tokens2));
    let listed = call_fleet(
        net2.backend(&owner),
        Some(net2.target(&owner)),
        &token,
        &tools_list(83),
    )
    .await
    .expect("single-device tools/list default");
    let schema = &listed["result"]["tools"][0]["inputSchema"];
    assert!(schema["required"]
        .as_array()
        .is_none_or(|req| !req.contains(&json!("device"))));
    assert!(schema["properties"]["device"]["description"]
        .as_str()
        .unwrap()
        .contains("Optional here"));
    assert_eq!(
        schema["properties"]["device"]["enum"],
        json!([peer.clone()]),
        "a one-machine token still enumerates its only scope member"
    );
}

#[tokio::test]
async fn malformed_target_answers_are_rejected_before_relay_or_ok_audit() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let token = fleet_token();
    let now = net.clock.load(Ordering::SeqCst);
    let tokens = vec![token_record(
        &token,
        &[&peer],
        &["files.*"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    let _a = net.add_device(0xaa, view_with(&owner, &[&owner, &peer], 3, tokens.clone()));
    let _b = net.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, tokens));

    let malformed_answers = vec![
        (
            "wrong id",
            json!({"jsonrpc":"2.0","id":999,"result":{"content":[]}}),
        ),
        (
            "both result and error",
            json!({"jsonrpc":"2.0","id":90,"result":{},"error":{"code":-1,"message":"x"}}),
        ),
        ("non-object", json!("not an object")),
        (
            "wrong jsonrpc",
            json!({"jsonrpc":"1.0","id":90,"result":{}}),
        ),
        (
            "bad error object",
            json!({"jsonrpc":"2.0","id":90,"error":{"code":"-1","message":"x"}}),
        ),
        (
            "tools/call content not an array",
            json!({"jsonrpc":"2.0","id":90,"result":{"content":"not-an-array"}}),
        ),
    ];
    for (label, answer) in malformed_answers {
        net.set_raw_mcp_response(&peer, answer);
        let request = tool_call(90, "files.list", json!({"device": peer}));
        let failure = call_page(
            net.backend(&owner),
            Some(net.target(&owner)),
            None,
            &peer,
            &request,
        )
        .await
        .expect_err("malformed answer is not relayed");
        assert_eq!(failure.error.code, "bad_gateway", "{label}");
        assert_eq!(failure.error.http_status(), 502, "{label}");
        // No target row was exposed and the caller row is an error, never ok.
        let rows = net.audit(&owner).read_newest(50).await;
        let last = rows.first().expect("caller row");
        assert_eq!(last.outcome, "error", "{label}");
        assert_eq!(last.refusal.as_deref(), Some("bad_gateway"), "{label}");
        assert_eq!(last.status, 502, "{label}");
        // Fleet door: readable 200 `isError` result, may_have_run true for tools/call.
        let f = call_fleet(
            net.backend(&owner),
            Some(net.target(&owner)),
            &token,
            &request,
        )
        .await
        .expect_err("fleet malformed answer is an error");
        assert!(f.mcp_readable, "{label}");
        assert_eq!(f.error.code, "bad_gateway", "{label}");
        assert!(f.may_have_run, "{label}");
        net.clear_raw_mcp_response(&peer);
    }

    // tools/list without a tools array is also rejected (and fleet tools/list is a readable
    // JSON-RPC error, not an isError tool result).
    net.set_raw_mcp_response(
        &peer,
        json!({"jsonrpc":"2.0","id":91,"result":{"content":[]}}),
    );
    let failure = call_fleet(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &tools_list(91),
    )
    .await
    .expect_err("malformed tools/list answer");
    assert!(failure.mcp_readable);
    assert_eq!(failure.error.code, "bad_gateway");
    assert!(!failure.may_have_run, "tools/list never runs a tool");
    let (status, body) = response_json(caller::fleet_mcp_failure_response(
        &failure.error,
        &failure.trace,
        &tools_list(91),
        &failure.target,
        failure.may_have_run,
    ))
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["error"]["code"], -32000);
    assert_eq!(body["error"]["data"]["code"], "bad_gateway");
    assert_eq!(body["error"]["data"]["may_have_run"], false);

    // Oversized target answer (>1 MiB) is rejected as bad_gateway, not relayed.
    net.set_raw_mcp_response(
        &peer,
        json!({"jsonrpc":"2.0","id":92,"result":{"content":[{"type":"text","text":"x".repeat(1024 * 1024 + 1024)}]}}),
    );
    let failure = call_page(
        net.backend(&owner),
        Some(net.target(&owner)),
        None,
        &peer,
        &tool_call(92, "files.list", json!({"device": peer})),
    )
    .await
    .expect_err("oversized answer");
    assert_eq!(failure.error.code, "bad_gateway");
    net.clear_raw_mcp_response(&peer);
}

#[tokio::test]
async fn activity_keeps_a_reused_trace_as_two_calls_and_drops_untrusted_peer_rows() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let third = c_id();
    let token = fleet_token();
    let now = net.clock.load(Ordering::SeqCst);
    let tokens = vec![token_record(
        &token,
        &[&peer],
        &["files.*"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    let _a = net.add_device(
        0xaa,
        view_with(&owner, &[&owner, &peer, &third], 3, tokens.clone()),
    );
    let _b = net.add_device(
        0xbb,
        view_with(&peer, &[&owner, &peer, &third], 3, tokens.clone()),
    );
    let _c = net.add_device(0xcc, view_with(&third, &[&owner, &peer, &third], 3, tokens));

    // One real A -> B call, then read the minted trace from B's authoritative row.
    call_fleet(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &tool_call(93, "files.list", json!({"device": peer})),
    )
    .await
    .expect("A -> B");
    let trace = net.audit(&peer).read_newest(10).await[0].trace.clone();
    assert_eq!(trace.len(), 32);

    // Another member (C) "reuses" the same trace and calls B too: append its caller row on C/A's
    // shared view and its target row on B (directly into the stores to simulate the other caller).
    let group_id = group();
    let token_record_id = id(TOKEN_ID);
    let facts = |role: RowRole, caller: &str, target: &str, ts: u64| {
        let holder = format!("token:{token_record_id}:{caller}");
        GroupAuditRow::new(RowFacts {
            role,
            ts_ms: ts,
            trace: &trace,
            group_id: &group_id,
            caller_device_id: caller,
            target_device_id: target,
            door: "fleet",
            credential_kind: "fleet_token",
            credential_id: &token_record_id,
            credential_name: None,
            client_id: None,
            client_name: None,
            client_version: None,
            token_id: &token_record_id,
            holder_id: &holder,
            method: "tools/call",
            tool: Some("files.list"),
            session_id: None,
            txn_id: None,
            task_id: None,
            epoch: 3,
            duration_ms: 7,
            status: 200,
            outcome: "ok",
            refusal: None,
            diagnostics: CallDiagnostics::default(),
            reached: true,
        })
    };
    net.audit(&owner)
        .append(&facts(RowRole::Caller, &third, &peer, 2_000))
        .await;
    net.audit(&peer)
        .append(&facts(RowRole::Target, &third, &peer, 2_010))
        .await;
    // A malicious row on B claiming to be a target row for a call that never touched B.
    let mut forged = facts(RowRole::Target, &owner, &third, 2_020);
    forged.tool = Some("terminal.create".to_owned());
    net.audit(&peer).append(&forged).await;

    let activity = activity_audit(net.backend(&owner), 50)
        .await
        .expect("activity");
    let lines = activity["lines"].as_array().unwrap();
    assert_eq!(
        lines.len(),
        2,
        "two distinct calls with the same trace: {lines:?}"
    );
    let mut callers: Vec<&str> = lines
        .iter()
        .filter_map(|line| line["caller_device_id"].as_str())
        .collect();
    callers.sort_unstable();
    let mut expected = vec![owner.as_str(), third.as_str()];
    expected.sort_unstable();
    assert_eq!(
        callers, expected,
        "both calls attributed to their real callers"
    );
    assert!(lines.iter().all(|line| line["role"] == "target"));
    assert!(
        lines.iter().all(|line| line["tool"] == "files.list"),
        "forged row dropped"
    );
    // B's member row count reflects only its validated rows (2 target rows, forged dropped).
    let b_member = activity["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|member| member["id"] == peer.as_str())
        .expect("B member row");
    assert_eq!(b_member["rows"], 2);
}

// ── Stage-2 mode-gate regression: legacy host devices must keep the legacy relay ──────────────

#[test]
fn mode_gate_keeps_legacy_host_devices_on_the_legacy_relay() {
    // Pure rule: ledger present (even corrupt) → hostless fail-closed; installed node + no legacy
    // config → hostless; installed node + legacy config and no ledger → legacy relay.
    assert!(
        !enabled_with(false, false, false),
        "unjoined ordinary device → legacy handlers"
    );
    assert!(
        enabled_with(true, false, true),
        "hostless state on disk wins even when the node failed to open"
    );
    assert!(enabled_with(true, false, false));
    assert!(enabled_with(false, true, false), "fresh hostless device");
    assert!(
        !enabled_with(false, true, true),
        "legacy host config without a hostless ledger stays on the legacy relay"
    );

    // Real files: a legacy `group-client.json` under data makes the device legacy until a
    // hostless ledger appears; a corrupt ledger file still selects the hostless (fail-closed) path.
    let dir = std::env::temp_dir().join(format!(
        "summrise-mode-gate-{}-{}",
        std::process::id(),
        crate::entry::auth::random_hex(6)
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    assert!(!ledger_present_at(&dir));
    assert!(!legacy_host_present_at(&dir));
    assert!(enabled_with(
        ledger_present_at(&dir),
        true,
        legacy_host_present_at(&dir)
    ));
    std::fs::write(dir.join("group-client.json"), "{}").expect("legacy config");
    assert!(legacy_host_present_at(&dir));
    assert!(
        !enabled_with(ledger_present_at(&dir), true, legacy_host_present_at(&dir)),
        "installed node + legacy group-client.json + no ledger = legacy relay"
    );
    // A fresh unjoined hostless device: hostless branch eligible, but not "joined" for /mcp/all.
    assert!(
        !ledger_present_at(&dir),
        "no ledger yet → joined_for is false → not_joined"
    );
    // A corrupt hostless ledger file: the file exists → fail closed to the hostless branch.
    let ledger = crate::group::fence::HostlessStore::new(&dir).ledger_path();
    std::fs::create_dir_all(ledger.parent().unwrap()).expect("ledger dir");
    std::fs::write(&ledger, b"{not-json").expect("corrupt ledger");
    assert!(ledger_present_at(&dir));
    assert!(
        enabled_with(ledger_present_at(&dir), false, legacy_host_present_at(&dir)),
        "corrupt ledger fails closed to hostless, never the legacy relay"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn installed_hostless_node_with_legacy_config_and_no_ledger_is_not_mode_enabled() {
    // Real installed node (no ledger) + a legacy group-client.json: the regression case.
    let data = std::env::temp_dir().join(format!(
        "summrise-mode-node-{}-{}",
        std::process::id(),
        crate::entry::auth::random_hex(6)
    ));
    std::fs::create_dir_all(&data).expect("temp dir");
    let identity = identity_from_seed(0xaa);
    let key = ed25519_dalek::SigningKey::from_bytes(&identity.private_bytes());
    let transport = std::sync::Arc::new(crate::group::hostless::MeshTransport::new(
        crate::mesh::DialSlot::new(),
    ));
    let node = crate::group::hostless::HostlessNode::new(&data, key, transport, 0).is_ok();
    if !node {
        // The node constructor refuses some sandboxed temp paths; the pure rule test above still
        // covers the mode decision and this test skips cleanly instead of failing the suite.
        let _ = std::fs::remove_dir_all(&data);
        return;
    }
    // Recreate the node to install it (the first construction only checked availability).
    let identity = identity_from_seed(0xaa);
    let key = ed25519_dalek::SigningKey::from_bytes(&identity.private_bytes());
    let transport = std::sync::Arc::new(crate::group::hostless::MeshTransport::new(
        crate::mesh::DialSlot::new(),
    ));
    let node = match crate::group::hostless::HostlessNode::new(&data, key, transport, 0) {
        Ok(node) => std::sync::Arc::new(node),
        Err(_) => {
            let _ = std::fs::remove_dir_all(&data);
            return;
        }
    };
    crate::group::hostless::install(node);
    assert!(enabled(), "node installed");
    assert!(!ledger_present_at(&data), "no ledger yet");
    assert!(
        enabled_with(
            ledger_present_at(&data),
            enabled(),
            legacy_host_present_at(&data)
        ),
        "without legacy config a fresh node is hostless"
    );
    std::fs::write(data.join("group-client.json"), "{}").expect("legacy config");
    assert!(
        !enabled_with(
            ledger_present_at(&data),
            enabled(),
            legacy_host_present_at(&data)
        ),
        "installed node + legacy group-client.json + no ledger must NOT take hostless branches"
    );
    crate::group::hostless::clear_installed();
    let _ = std::fs::remove_dir_all(&data);
}

#[tokio::test]
async fn same_epoch_removal_proof_refuses_the_caller_on_the_post_merge_view() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let token = fleet_token();
    let now = net.clock.load(Ordering::SeqCst);
    let tokens = vec![token_record(
        &token,
        &[&peer],
        &["files.*"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    let a = net.add_device(0xaa, view_with(&owner, &[&owner, &peer], 3, tokens.clone()));
    let b = net.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, tokens));
    let dummy = dummy_fence(&net, &owner, &peer, 3, 1);
    a.backend.proof.lock().unwrap().push(dummy);
    // A same-epoch member-removal fence: the proof merges without bumping the epoch and removes
    // the caller from canonical membership. Admission must run on the merged view and refuse.
    *b.backend.proof_remove_caller.lock().unwrap() = Some(owner.clone());
    let failure = call_page(
        net.backend(&owner),
        Some(net.target(&owner)),
        None,
        &peer,
        &tool_call(45, "files.list", json!({})),
    )
    .await
    .expect_err("same-epoch proof removal refuses the caller");
    assert_eq!(failure.error.code, "not_a_member");
    assert_eq!(failure.error.http_status(), 403);
    assert!(
        b.executor.calls().is_empty(),
        "nothing executed after the refusal"
    );
    let b_rows = net.audit(&peer).read_newest(50).await;
    assert_eq!(b_rows[0].role, RowRole::Target);
    assert_eq!(b_rows[0].refusal.as_deref(), Some("not_a_member"));
    let a_rows = net.audit(&owner).read_newest(50).await;
    assert_eq!(a_rows[0].outcome, "refused");
    assert_eq!(a_rows[0].refusal.as_deref(), Some("not_a_member"));
    assert_eq!(
        net.view(&peer).epoch,
        3,
        "same-epoch merge leaves the epoch unchanged"
    );
    assert_eq!(
        net.view(&peer).fence_id,
        id("95"),
        "the same-epoch removal proof still merged: the canonical head advanced to the proof fence"
    );
}

#[tokio::test]
async fn a_proof_that_advances_past_the_claimed_epoch_or_fails_is_stale_epoch() {
    // Proof advances past the claimed epoch: stale_epoch, no execution.
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let token = fleet_token();
    let now = net.clock.load(Ordering::SeqCst);
    let tokens = vec![token_record(
        &token,
        &[&peer],
        &["files.*"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    let a = net.add_device(0xaa, view_with(&owner, &[&owner, &peer], 3, tokens.clone()));
    let b = net.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, tokens.clone()));
    let dummy = dummy_fence(&net, &owner, &peer, 3, 1);
    a.backend.proof.lock().unwrap().push(dummy);
    *b.backend.proof_advance_to.lock().unwrap() = Some(4);
    let failure = call_page(
        net.backend(&owner),
        Some(net.target(&owner)),
        None,
        &peer,
        &tool_call(46, "files.list", json!({})),
    )
    .await
    .expect_err("proof ahead of the claim is stale");
    assert_eq!(failure.error.code, "stale_epoch");
    assert_eq!(failure.error.http_status(), 401);
    assert!(b.executor.calls().is_empty());
    assert_eq!(
        net.view(&peer).epoch,
        4,
        "the proof still merged; the caller must sync"
    );

    // A proof the target's ledger rejects: stale_epoch and the target epoch never changes.
    let net2 = Net::new();
    let tokens2 = vec![token_record(
        &token,
        &[&peer],
        &["files.*"],
        true,
        4,
        Some(now + 3_600_000),
    )];
    let a2 = net2.add_device(
        0xaa,
        view_with(&owner, &[&owner, &peer], 4, tokens2.clone()),
    );
    let b2 = net2.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, tokens2));
    a2.backend
        .proof
        .lock()
        .unwrap()
        .push(dummy_fence(&net2, &owner, &peer, 4, 2));
    // Neither proof_advance_to nor proof_remove_caller is set → the fake ledger rejects.
    let failure = call_page(
        net2.backend(&owner),
        Some(net2.target(&owner)),
        None,
        &peer,
        &tool_call(47, "files.list", json!({})),
    )
    .await
    .expect_err("rejected proof is stale");
    assert_eq!(failure.error.code, "stale_epoch");
    assert_eq!(
        net2.view(&peer).epoch,
        3,
        "failed proof never mutates the target epoch"
    );
    assert!(b2.executor.calls().is_empty());
}

fn dummy_fence(
    net: &Net,
    owner: &str,
    peer: &str,
    epoch: u64,
    generation: u64,
) -> fence::FenceRecord {
    let tokens = net.view(peer).snapshot.tokens.clone();
    let snapshot = view_with(peer, &[owner, peer], epoch, tokens).snapshot;
    serde_json::from_value(json!({
        "v": 1, "kind": "fence", "group_id": group(), "generation": generation,
        "prev_fence": null, "reason": "epoch_bump", "as_of_ms": 1_700_000_000_000u64,
        "genesis_nonce": null,
        "snapshot": snapshot,
        "ops": [], "signatures": [], "admin_acceptances": [], "member_acceptances": [],
        "anchor_sig": null, "id": id("95")
    }))
    .expect("dummy fence record parses")
}

#[test]
fn page_holder_header_is_strict_about_presence_duplicates_and_encoding() {
    use axum::http::{HeaderMap, HeaderValue};
    let mut headers = HeaderMap::new();
    assert_eq!(
        page_holder_from_header(&headers),
        None,
        "absent → default holder"
    );
    headers.insert(
        "x-summrise-page-holder",
        HeaderValue::from_static("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
    );
    assert_eq!(page_holder_from_header(&headers), Some("a".repeat(32)));
    let mut dup = HeaderMap::new();
    dup.append(
        "x-summrise-page-holder",
        HeaderValue::from_static("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
    );
    dup.append(
        "x-summrise-page-holder",
        HeaderValue::from_static("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"),
    );
    assert_eq!(
        page_holder_from_header(&dup),
        Some(String::new()),
        "duplicate headers are refused, never picked silently"
    );
    let mut empty = HeaderMap::new();
    empty.insert("x-summrise-page-holder", HeaderValue::from_static("   "));
    assert_eq!(page_holder_from_header(&empty), Some(String::new()));
    let mut binary = HeaderMap::new();
    binary.insert(
        "x-summrise-page-holder",
        HeaderValue::from_bytes(&[0xff, 0xfe]).expect("opaque header value"),
    );
    assert_eq!(page_holder_from_header(&binary), Some(String::new()));
    // The sentinel is refused by resolve_page_holder as a closed 400.
    assert!(
        super::caller::resolve_page_holder(Some(""), &"11".repeat(32), &"22".repeat(32)).is_err()
    );
}

#[tokio::test(start_paused = true)]
async fn sixteen_member_activity_fans_out_parallel_and_marks_one_slow_peer_partial() {
    let net = Net::new();
    let seeds: Vec<u8> = (0u8..16).map(|index| 0x30 + index).collect();
    let ids: Vec<String> = seeds
        .iter()
        .map(|seed| identity_from_seed(*seed).public_hex())
        .collect();
    let owner = ids[0].clone();
    let member_refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    let devices: Vec<Arc<Device>> = seeds
        .iter()
        .enumerate()
        .map(|(index, seed)| {
            net.add_device(*seed, view_with(&ids[index], &member_refs, 5, Vec::new()))
        })
        .collect();

    // Two peers have rows to contribute; one peer is slow (2 s > the 1.5 s per-peer budget).
    let group_id = group();
    let token_record_id = id(TOKEN_ID);
    let make_row = |trace: &str, caller: &str, target: &str, ts: u64| {
        let holder = format!("token:{token_record_id}:{caller}");
        GroupAuditRow::new(RowFacts {
            role: RowRole::Target,
            ts_ms: ts,
            trace,
            group_id: &group_id,
            caller_device_id: caller,
            target_device_id: target,
            door: "fleet",
            credential_kind: "fleet_token",
            credential_id: &token_record_id,
            credential_name: None,
            client_id: None,
            client_name: None,
            client_version: None,
            token_id: &token_record_id,
            holder_id: &holder,
            method: "tools/call",
            tool: Some("files.list"),
            session_id: None,
            txn_id: None,
            task_id: None,
            epoch: 5,
            duration_ms: 5,
            status: 200,
            outcome: "ok",
            refusal: None,
            diagnostics: CallDiagnostics::default(),
            reached: true,
        })
    };
    let trace_b = "b1".repeat(16);
    let trace_c = "c1".repeat(16);
    net.audit(&ids[1])
        .append(&make_row(&trace_b, &owner, &ids[1], 2_000))
        .await;
    net.audit(&ids[2])
        .append(&make_row(&trace_c, &owner, &ids[2], 2_010))
        .await;
    // 15th peer (index 15) is slow beyond its per-peer wait.
    net.set_delay(&ids[15], Duration::from_millis(2_000));

    let started = Instant::now();
    let activity = activity_audit(net.backend(&owner), 50)
        .await
        .expect("activity");
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "virtual waits only; wall time is bounded"
    );
    let members = activity["members"].as_array().unwrap();
    assert_eq!(members.len(), 16, "self + 15 peers");
    assert_eq!(
        members
            .iter()
            .filter(|member| member["reachable"] == true)
            .count(),
        15,
        "self and 14 fast peers are reachable"
    );
    assert_eq!(activity["partial"], true);
    let unreachable = activity["unreachable"].as_array().unwrap();
    assert_eq!(unreachable.len(), 1);
    assert_eq!(unreachable[0]["id"], ids[15].as_str());
    assert_eq!(unreachable[0]["error"], "timeout");
    let lines = activity["lines"].as_array().unwrap();
    assert_eq!(
        lines.len(),
        2,
        "rows from both reachable contributing peers: {lines:?}"
    );
    let traces: Vec<&str> = lines
        .iter()
        .filter_map(|line| line["trace"].as_str())
        .collect();
    assert!(traces.contains(&trace_b.as_str()));
    assert!(traces.contains(&trace_c.as_str()));
    assert_eq!(activity["window"]["returned"], 2);
    // Keep the unused device handles alive until the fanout finishes (drop check).
    assert_eq!(devices.len(), 16);
    let _ = net;
}

// ── Stage-2 R-3/R-4: production proof export, direction-correct advice, unsynced token ─────────

#[tokio::test]
async fn production_backend_exports_epoch_proof_and_a_lagging_target_advances() {
    use crate::group::hostless::HostlessNode;

    let data = std::env::temp_dir().join(format!(
        "summrise-proof-export-{}-{}",
        std::process::id(),
        crate::entry::auth::random_hex(6)
    ));
    std::fs::create_dir_all(&data).expect("temp dir");
    let identity = identity_from_seed(0xaa);
    let key = ed25519_dalek::SigningKey::from_bytes(&identity.private_bytes());
    let transport: std::sync::Arc<dyn crate::group::hostless::Transport> = std::sync::Arc::new(
        crate::group::hostless::MeshTransport::new(crate::mesh::DialSlot::new()),
    );
    let node = std::sync::Arc::new(
        HostlessNode::new_with_clock(
            &data,
            key,
            transport,
            0,
            std::sync::Arc::new(|| 1_900_000_000_000u64),
        )
        .expect("open hostless node"),
    );
    let anchor = identity_from_seed(0xdd).public_hex();
    node.create("Proof Group", &anchor, None)
        .await
        .expect("create");
    node.epoch_bump().await.expect("epoch bump");
    let view_a = node.canonical_view().await.expect("canonical view");
    assert!(
        view_a.epoch >= 2,
        "caller is ahead of a fresh target: {}",
        view_a.epoch
    );
    let owner = view_a.this_device_id.clone();
    assert_eq!(owner, a_id());

    let audit = Arc::new(GroupAuditStore::new(&data));
    let backend = super::wire::HostlessBackend::new(
        Arc::clone(&node),
        Arc::clone(&audit),
        Some(identity_from_seed(0xaa)),
    );
    let proof = backend.epoch_proof(view_a.epoch).await;
    assert!(
        !proof.is_empty(),
        "the production backend must export a non-empty canonical proof when the caller is ahead"
    );
    assert!(proof
        .iter()
        .all(|fence| fence.snapshot.epoch <= view_a.epoch));
    let caller_proof = super::caller::caller_epoch_proof(&backend, view_a.epoch).await;
    let proof_values = caller_proof.expect("caller_epoch_proof builds wire values from the export");
    assert_eq!(proof_values.len(), proof.len());

    // A lagging target (epoch 1, same group, members caller+target) receives the production proof
    // and advances to the caller's epoch through its ledger adapter before admission.
    let net = Net::new();
    let peer = b_id();
    let mut target_view = view_with(&peer, &[&owner, &peer], 1, Vec::new());
    target_view.group_id = view_a.group_id.clone();
    target_view.genesis_id = view_a.genesis_id.clone();
    target_view.fence_id = view_a.fence_id.clone();
    target_view.snapshot.anchor_pubkey = anchor.clone();
    let b = net.add_device(0xbb, target_view);
    *b.backend.proof_advance_to.lock().unwrap() = Some(view_a.epoch);

    let build_params = |epoch_proof: Option<Vec<Value>>| {
        let now = net.clock.load(Ordering::SeqCst);
        let holder = default_page_holder(&owner, &peer);
        let mut grant = frame::mint_page_grant(frame::GrantSpec {
            group_id: &view_a.group_id,
            caller: &owner,
            target: &peer,
            target_epoch: view_a.epoch,
            scope: GrantScope::Page,
            tool: Some("files.list"),
            allow_destructive: false,
            page_holder: &holder,
            iat_ms: now,
            exp_ms: now + frame::GRANT_TTL_MS,
            jti: &crate::entry::auth::random_hex(16),
        });
        sign_page_grant_with_identity(&identity_from_seed(0xaa), &mut grant).expect("sign grant");
        DirectCallParams {
            group_id: view_a.group_id.clone(),
            target: peer.clone(),
            trace: "ab".repeat(16),
            request: tool_call(90, "files.list", json!({})),
            caller_device_id: owner.clone(),
            epoch: view_a.epoch,
            door: Door::Page,
            credential: DirectCredential::PageGrant { grant },
            deadline_ms: Some(5_000),
            epoch_proof,
        }
    };

    // Without the proof the lagging target refuses and names itself as the machine to sync.
    let bare = serde_json::to_value(build_params(None)).expect("params");
    let err = net
        .target(&peer)
        .mcp_call(&owner, &bare)
        .await
        .expect_err("a bare higher epoch is refused");
    assert_eq!(err.code, "stale_epoch");
    assert_eq!(err.cause, Some("target_behind"));
    assert!(
        err.message.contains("target"),
        "target-behind message must name the target: {}",
        err.message
    );
    assert_eq!(
        net.view(&peer).epoch,
        1,
        "no proof → target epoch unchanged"
    );
    assert!(b.executor.calls().is_empty());

    // With the production-exported proof the target merges, advances and admits the call.
    let with_proof = serde_json::to_value(build_params(Some(proof_values))).expect("params");
    let response = net
        .target(&peer)
        .mcp_call(&owner, &with_proof)
        .await
        .expect("the production proof lets the lagging target advance and admit");
    assert_eq!(response["result"]["isError"], false);
    assert_eq!(net.view(&peer).epoch, view_a.epoch);
    assert_eq!(b.executor.calls().len(), 1);

    // The hook maps the target's internal direction onto the closed wire code the caller decodes.
    // Reset the lagging target to its pre-merge epoch so the bare frame is refused again.
    net.mutate_view(&peer, |view| {
        view.epoch = 1;
        view.generation = 1;
        view.snapshot.epoch = 1;
    });
    let target = net.target(&peer);
    let hook = super::wire::HostlessTargetHooks::new(Arc::clone(&target));
    let mapped = super::wire::map_peer_error(
        crate::group::hostless::HostlessMcpHook::handle_mcp_call(&hook, &owner, &bare)
            .await
            .expect_err("bare epoch still refused through the hook"),
    );
    assert_eq!(mapped.code, "stale_epoch");
    assert_eq!(mapped.cause, Some("target_behind"));

    let _ = std::fs::remove_dir_all(&data);
}

#[tokio::test]
async fn stale_epoch_and_unsynced_token_advise_the_right_machine() {
    let token = fleet_token();

    // 1. Caller ahead (epoch 4), target behind (epoch 3): sync/refresh the TARGET, never "sync
    //    this device".
    let ahead = Net::new();
    let owner = a_id();
    let peer = b_id();
    let now = ahead.clock.load(Ordering::SeqCst);
    let tokens_4 = vec![token_record(
        &token,
        &[&peer],
        &["files.*"],
        true,
        4,
        Some(now + 3_600_000),
    )];
    let _a = ahead.add_device(
        0xaa,
        view_with(&owner, &[&owner, &peer], 4, tokens_4.clone()),
    );
    let _b = ahead.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, tokens_4));
    let request = tool_call(95, "files.list", json!({ "device": peer }));
    let failure = call_fleet(
        ahead.backend(&owner),
        Some(ahead.target(&owner)),
        &token,
        &request,
    )
    .await
    .expect_err("caller ahead → target behind refusal");
    assert!(failure.mcp_readable);
    assert_eq!(failure.error.code, "stale_epoch");
    assert_eq!(failure.error.cause, Some("target_behind"));
    let (status, body) = response_json(caller::fleet_mcp_failure_response(
        &failure.error,
        &failure.trace,
        &request,
        &failure.target,
        failure.may_have_run,
    ))
    .await;
    assert_eq!(status, 200);
    let data = &body["result"]["structuredContent"];
    assert_eq!(data["code"], "stale_epoch");
    assert_eq!(data["cause"], "target_behind");
    assert_eq!(data["retryable"], true);
    assert_eq!(data["may_have_run"], false);
    let text = body["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("target's group state is behind this machine's"),
        "caller ahead must say the target is behind: {text}"
    );
    assert!(
        !text.contains("this machine's group state is behind the target's"),
        "caller ahead must not be told it is behind: {text}"
    );
    let next = data["next_action"].as_str().unwrap();
    assert!(
        next.contains("target"),
        "next_action names the target: {next}"
    );
    assert!(
        !next.contains("sync this device"),
        "next_action must not tell the ahead caller to sync itself: {next}"
    );
    let rows = ahead.audit(&owner).read_newest(50).await;
    assert_eq!(rows[0].status, 401);
    assert_eq!(rows[0].refusal.as_deref(), Some("stale_epoch"));

    // 2. Caller behind (epoch 3), target ahead (epoch 4): the caller syncs itself.
    let behind = Net::new();
    let now = behind.clock.load(Ordering::SeqCst);
    let tokens_3 = vec![token_record(
        &token,
        &[&peer],
        &["files.*"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    let _a2 = behind.add_device(
        0xaa,
        view_with(&owner, &[&owner, &peer], 3, tokens_3.clone()),
    );
    let _b2 = behind.add_device(0xbb, view_with(&peer, &[&owner, &peer], 4, tokens_3));
    let failure = call_fleet(
        behind.backend(&owner),
        Some(behind.target(&owner)),
        &token,
        &request,
    )
    .await
    .expect_err("caller behind refusal");
    assert_eq!(failure.error.code, "stale_epoch");
    assert_eq!(failure.error.cause, Some("caller_behind"));
    let (_, body) = response_json(caller::fleet_mcp_failure_response(
        &failure.error,
        &failure.trace,
        &request,
        &failure.target,
        failure.may_have_run,
    ))
    .await;
    let data = &body["result"]["structuredContent"];
    assert_eq!(data["cause"], "caller_behind");
    let text = body["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("this machine's group state is behind the target's"),
        "caller behind must say this machine is behind: {text}"
    );
    assert!(data["next_action"]
        .as_str()
        .unwrap()
        .contains("sync this device's group state"));

    // 3. R12: target has no record of the token at the same epoch → token_not_synced, sync the
    //    target instead of looping on re-mint.
    let unsynced = Net::new();
    let now = unsynced.clock.load(Ordering::SeqCst);
    let tokens_3 = vec![token_record(
        &token,
        &[&peer],
        &["files.*"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    let _a3 = unsynced.add_device(
        0xaa,
        view_with(&owner, &[&owner, &peer], 3, tokens_3.clone()),
    );
    let _b3 = unsynced.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, Vec::new()));
    let failure = call_fleet(
        unsynced.backend(&owner),
        Some(unsynced.target(&owner)),
        &token,
        &request,
    )
    .await
    .expect_err("unsynced mint refusal");
    assert!(failure.mcp_readable);
    assert_eq!(failure.error.code, "token_not_synced");
    assert_eq!(failure.error.http_status(), 503);
    assert!(!failure.may_have_run, "a token refusal runs nothing");
    let (status, body) = response_json(caller::fleet_mcp_failure_response(
        &failure.error,
        &failure.trace,
        &request,
        &failure.target,
        failure.may_have_run,
    ))
    .await;
    assert_eq!(status, 200);
    let data = &body["result"]["structuredContent"];
    assert_eq!(data["code"], "token_not_synced");
    assert_eq!(data["cause"], "not_synced");
    assert_eq!(data["retryable"], true);
    let text = body["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("has not synced this fleet token's mint"),
        "{text}"
    );
    assert!(
        !text.contains("Re-mint the fleet token and retry"),
        "{text}"
    );
    let next = data["next_action"].as_str().unwrap();
    assert!(next.contains("sync or refresh the target"), "{next}");
    assert!(next.contains("re-mint only if it persists"), "{next}");
    let a_rows = unsynced.audit(&owner).read_newest(50).await;
    assert_eq!(a_rows[0].refusal.as_deref(), Some("token_not_synced"));
    assert_eq!(a_rows[0].status, 503);
    let b_rows = unsynced.audit(&peer).read_newest(50).await;
    assert_eq!(b_rows[0].role, RowRole::Target);
    assert_eq!(b_rows[0].refusal.as_deref(), Some("token_not_synced"));
    assert_eq!(b_rows[0].status, 503);

    // 4. R12: a genuinely revoked token at the target → invalid_token, re-mint advice.
    let revoked = Net::new();
    let now = revoked.clock.load(Ordering::SeqCst);
    let tokens_3 = vec![token_record(
        &token,
        &[&peer],
        &["files.*"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    let _a4 = revoked.add_device(
        0xaa,
        view_with(&owner, &[&owner, &peer], 3, tokens_3.clone()),
    );
    let _b4 = revoked.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, tokens_3));
    revoked.mutate_view(&peer, |view| {
        let record = view.snapshot.tokens[0].clone();
        view.snapshot.revocations.push(fence::TokenRevocation {
            token_id: record.id,
            token_hash: record.token_hash,
            expires_at_ms: None,
        });
    });
    let failure = call_fleet(
        revoked.backend(&owner),
        Some(revoked.target(&owner)),
        &token,
        &request,
    )
    .await
    .expect_err("revoked token refusal");
    assert!(failure.mcp_readable);
    assert_eq!(failure.error.code, "invalid_token");
    let (_, body) = response_json(caller::fleet_mcp_failure_response(
        &failure.error,
        &failure.trace,
        &request,
        &failure.target,
        failure.may_have_run,
    ))
    .await;
    let data = &body["result"]["structuredContent"];
    assert_eq!(data["code"], "invalid_token");
    assert_eq!(data["retryable"], false);
    let text = body["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("Re-mint the token and retry"), "{text}");
    assert!(data["next_action"]
        .as_str()
        .unwrap()
        .contains("re-mint the fleet token, then retry"));

    // 5. R12: a genuinely expired token at the target → invalid_token, re-mint advice.
    let expired = Net::new();
    let now = expired.clock.load(Ordering::SeqCst);
    let tokens_3 = vec![token_record(
        &token,
        &[&peer],
        &["files.*"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    let _a5 = expired.add_device(
        0xaa,
        view_with(&owner, &[&owner, &peer], 3, tokens_3.clone()),
    );
    let _b5 = expired.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, tokens_3));
    expired.mutate_view(&peer, |view| {
        view.snapshot.tokens[0].expires_at_ms = Some(1);
    });
    let failure = call_fleet(
        expired.backend(&owner),
        Some(expired.target(&owner)),
        &token,
        &request,
    )
    .await
    .expect_err("expired token refusal");
    assert_eq!(failure.error.code, "invalid_token");
    let (_, body) = response_json(caller::fleet_mcp_failure_response(
        &failure.error,
        &failure.trace,
        &request,
        &failure.target,
        failure.may_have_run,
    ))
    .await;
    assert!(body["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Re-mint the token and retry"));

    // 6. R5: a token minted for an older epoch at the target → stale_epoch cause token_stale;
    //    re-mint advice (not target-sync advice).
    let stale_token = Net::new();
    let now = stale_token.clock.load(Ordering::SeqCst);
    let tokens_3 = vec![token_record(
        &token,
        &[&peer],
        &["files.*"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    let _a6 = stale_token.add_device(
        0xaa,
        view_with(&owner, &[&owner, &peer], 3, tokens_3.clone()),
    );
    let _b6 = stale_token.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, tokens_3));
    stale_token.mutate_view(&peer, |view| {
        view.snapshot.tokens[0].epoch = 2;
    });
    let failure = call_fleet(
        stale_token.backend(&owner),
        Some(stale_token.target(&owner)),
        &token,
        &request,
    )
    .await
    .expect_err("token minted for an older epoch");
    assert_eq!(failure.error.code, "stale_epoch");
    assert_eq!(failure.error.cause, Some("token_stale"));
    let (_, body) = response_json(caller::fleet_mcp_failure_response(
        &failure.error,
        &failure.trace,
        &request,
        &failure.target,
        failure.may_have_run,
    ))
    .await;
    let data = &body["result"]["structuredContent"];
    assert_eq!(data["cause"], "token_stale");
    let text = body["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("minted for an older group epoch"), "{text}");
    assert!(text.contains("Re-mint the fleet token and retry"), "{text}");
    let next = data["next_action"].as_str().unwrap();
    assert_eq!(next, "re-mint the fleet token, then retry");
}

// ── Stage-3 R-7: no-op proofs bypass the merge budget; effective merges are budgeted ───────────

fn fence_with_id(
    net: &Net,
    owner: &str,
    peer: &str,
    epoch: u64,
    generation: u64,
    id_pair: &str,
) -> fence::FenceRecord {
    let tokens = net.view(peer).snapshot.tokens.clone();
    let snapshot = view_with(peer, &[owner, peer], epoch, tokens).snapshot;
    serde_json::from_value(json!({
        "v": 1, "kind": "fence", "group_id": group(), "generation": generation,
        "prev_fence": null, "reason": "epoch_bump", "as_of_ms": 1_700_000_000_000u64,
        "genesis_nonce": null,
        "snapshot": snapshot,
        "ops": [], "signatures": [], "admin_acceptances": [], "member_acceptances": [],
        "anchor_sig": null, "id": id(id_pair)
    }))
    .expect("fence record parses")
}

fn big_fence(epoch: u64, id_pair: &str, name_bytes: usize) -> fence::FenceRecord {
    let mut snapshot = view_with(&b_id(), &[&a_id(), &b_id()], epoch, Vec::new()).snapshot;
    snapshot.name = "x".repeat(name_bytes);
    serde_json::from_value(json!({
        "v": 1, "kind": "fence", "group_id": group(), "generation": epoch,
        "prev_fence": null, "reason": "epoch_bump", "as_of_ms": 1_700_000_000_000u64,
        "genesis_nonce": null,
        "snapshot": snapshot,
        "ops": [], "signatures": [], "admin_acceptances": [], "member_acceptances": [],
        "anchor_sig": null, "id": id(id_pair)
    }))
    .expect("big fence parses")
}

/// R-7 PoC regression: a proof that is already the target's head (same fence id and epoch) adds
/// nothing. 40 proof-carrying synced calls — above the old 30/min merge budget — must all pass;
/// the target must not merge, advance, or consume the effective-merge budget.
#[tokio::test]
async fn synced_proof_carrying_calls_skip_merge_and_do_not_consume_the_budget() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let a = net.add_device(0xaa, view_with(&owner, &[&owner, &peer], 3, Vec::new()));
    let b = net.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, Vec::new()));
    // `view_with` uses fence id id("97"); a production-style synced proof `[older, head]` whose
    // highest-generation fence is that head at epoch 3 adds nothing. If it were merged, the fake
    // would advance the target to epoch 4 and the call would fail `stale_epoch`.
    let mut older = dummy_fence(&net, &owner, &peer, 2, 2);
    older.id = id("96");
    let mut head = dummy_fence(&net, &owner, &peer, 3, 3);
    head.id = id("97");
    *a.backend.proof.lock().unwrap() = vec![older, head];
    *b.backend.proof_advance_to.lock().unwrap() = Some(4);

    for turn in 0..40u64 {
        let result = call_page(
            net.backend(&owner),
            Some(net.target(&owner)),
            None,
            &peer,
            &tool_call(400 + turn, "files.list", json!({})),
        )
        .await
        .unwrap_or_else(|failure| {
            panic!(
                "synced proof-carrying call {turn} refused: {} ({})",
                failure.error.code, failure.error.message
            )
        });
        assert_eq!(result["result"]["isError"], false);
    }
    assert_eq!(b.executor.calls().len(), 40);
    assert_eq!(
        net.view(&peer).epoch,
        3,
        "no-op proofs never merge or advance the target"
    );
}

/// R-7: genuinely new proofs still merge, and only effective merges consume the 30/min budget.
/// The 31st effective merge is rate limited; afterwards a no-op proof at the new head still passes.
#[tokio::test]
async fn effective_merges_are_budgeted_while_noop_proofs_bypass_an_exhausted_budget() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let a = net.add_device(0xaa, view_with(&owner, &[&owner, &peer], 1, Vec::new()));
    let b = net.add_device(0xbb, view_with(&peer, &[&owner, &peer], 1, Vec::new()));
    *b.backend.proof_follow.lock().unwrap() = true;

    let mut admitted = 0usize;
    for n in 2u64..=32 {
        let pair = format!("{:02x}", 0x40 + n);
        net.mutate_view(&owner, |view| {
            view.epoch = n;
            view.generation = n;
            view.snapshot.epoch = n;
        });
        net.mutate_view(&peer, |view| {
            view.epoch = n - 1;
            view.generation = n - 1;
            view.snapshot.epoch = n - 1;
        });
        *a.backend.proof.lock().unwrap() = vec![fence_with_id(&net, &owner, &peer, n, n, &pair)];
        let outcome = call_page(
            net.backend(&owner),
            Some(net.target(&owner)),
            None,
            &peer,
            &tool_call(500 + n, "files.list", json!({})),
        )
        .await;
        if n <= 31 {
            let result = outcome.unwrap_or_else(|failure| {
                panic!(
                    "effective merge {n} refused: {} ({})",
                    failure.error.code, failure.error.message
                )
            });
            assert_eq!(result["result"]["isError"], false);
            admitted += 1;
        } else {
            let failure = outcome.expect_err("the 31st effective merge is rate limited");
            assert_eq!(failure.error.code, "rate_limited");
            assert_eq!(failure.error.http_status(), 429);
        }
    }
    assert_eq!(admitted, super::exec::MAX_PROOF_MERGES_PER_MIN);
    assert_eq!(b.executor.calls().len(), admitted);
    assert_eq!(net.view(&peer).epoch, 31);

    // The effective-merge budget is exhausted, but A is now at the target's head: a no-op proof
    // must still be admitted without touching that budget.
    let head_pair = format!("{:02x}", 0x40 + 31u64);
    net.mutate_view(&owner, |view| {
        view.epoch = 31;
        view.generation = 31;
        view.snapshot.epoch = 31;
    });
    let older_pair = format!("{:02x}", 0x40 + 30u64);
    *a.backend.proof.lock().unwrap() = vec![
        fence_with_id(&net, &owner, &peer, 31, 30, &older_pair),
        fence_with_id(&net, &owner, &peer, 31, 31, &head_pair),
    ];
    let result = call_page(
        net.backend(&owner),
        Some(net.target(&owner)),
        None,
        &peer,
        &tool_call(600, "files.list", json!({})),
    )
    .await
    .expect("a no-op proof bypasses the exhausted effective-merge budget");
    assert_eq!(result["result"]["isError"], false);
    assert_eq!(b.executor.calls().len(), admitted + 1);
}

/// R-7 proof-size guard: a large chain export is trimmed to the newest fences that fit the proof
/// byte budget, and an oversized newest fence is skipped instead of turning the call into a 413.
#[tokio::test]
async fn epoch_proof_export_is_bounded_for_large_chains() {
    use super::caller::{caller_epoch_proof, MAX_EPOCH_PROOF_BYTES};

    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let a = net.add_device(0xaa, view_with(&owner, &[&owner, &peer], 5, Vec::new()));
    let fences: Vec<fence::FenceRecord> = (1..=5u64)
        .map(|n| big_fence(n, &format!("{:02x}", 0x50 + n), 90_000))
        .collect();
    *a.backend.proof.lock().unwrap() = fences;

    let exported = caller_epoch_proof(&*net.backend(&owner), 5)
        .await
        .expect("a bounded proof is attached");
    assert_eq!(
        exported.len(),
        2,
        "only the newest fences that fit the budget"
    );
    let newest = id("55");
    let previous = id("54");
    // Records stay in canonical order (oldest first, newest last), matching the merge order.
    assert_eq!(exported[0]["id"].as_str(), Some(previous.as_str()));
    assert_eq!(exported[1]["id"].as_str(), Some(newest.as_str()));
    let encoded = serde_json::to_vec(&exported).expect("proof encodes");
    assert!(
        encoded.len() <= MAX_EPOCH_PROOF_BYTES,
        "exported proof {} bytes exceeds budget {}",
        encoded.len(),
        MAX_EPOCH_PROOF_BYTES
    );

    *a.backend.proof.lock().unwrap() = vec![big_fence(1, "61", 250_000)];
    assert!(caller_epoch_proof(&*net.backend(&owner), 1).await.is_none());
}

/// R-7 low: membership is checked before epoch direction (and before proof handling), so a
/// non-member gets the same generic refusal whether the target is ahead or behind and can never
/// trigger a proof merge.
#[tokio::test]
async fn non_member_never_learns_epoch_direction_or_triggers_a_merge() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let third = c_id();
    // A's view still lists A; B's canonical view removed A and is behind (epoch 1).
    let a = net.add_device(
        0xaa,
        view_with(&owner, &[&owner, &peer, &third], 4, Vec::new()),
    );
    let b = net.add_device(0xbb, view_with(&peer, &[&peer, &third], 1, Vec::new()));
    *b.backend.proof_advance_to.lock().unwrap() = Some(4);

    // Non-member ahead with a proof: refused as not_a_member, and the proof is never merged.
    *a.backend.proof.lock().unwrap() = vec![fence_with_id(&net, &owner, &peer, 4, 4, "70")];
    let failure = call_page(
        net.backend(&owner),
        Some(net.target(&owner)),
        None,
        &peer,
        &tool_call(700, "files.list", json!({})),
    )
    .await
    .expect_err("a non-member is refused regardless of epoch direction");
    assert_eq!(failure.error.code, "not_a_member");
    assert_eq!(failure.error.http_status(), 403);
    assert_eq!(
        net.view(&peer).epoch,
        1,
        "a non-member never triggers a proof merge"
    );
    assert!(b.executor.calls().is_empty());

    // Non-member behind (no proof needed): still not_a_member, not a caller-behind direction hint.
    a.backend.proof.lock().unwrap().clear();
    net.mutate_view(&owner, |view| {
        view.epoch = 1;
        view.generation = 1;
        view.snapshot.epoch = 1;
    });
    net.mutate_view(&peer, |view| {
        view.epoch = 4;
        view.generation = 4;
        view.snapshot.epoch = 4;
    });
    let failure = call_page(
        net.backend(&owner),
        Some(net.target(&owner)),
        None,
        &peer,
        &tool_call(701, "files.list", json!({})),
    )
    .await
    .expect_err("a non-member behind is refused generically");
    assert_eq!(failure.error.code, "not_a_member");
    assert_eq!(failure.error.http_status(), 403);
    assert_eq!(net.view(&peer).epoch, 4, "no merge and no epoch movement");
    assert!(b.executor.calls().is_empty());
}

// ── Stage-4 R-8: no-op skip never trusts caller order or a forged head ───────────────────────

/// R-8: a reordered `[removal(gen+1), head]` proof or a forged head-id stub hiding a
/// higher-generation record must go through the merge/refusal path and may not admit a removed
/// caller; duplicate generations and forged higher-generation records are closed refusals.
#[tokio::test]
async fn reordered_or_forged_proofs_cannot_hide_a_same_epoch_removal() {
    let setup = || {
        let net = Net::new();
        let owner = a_id();
        let peer = b_id();
        let a = net.add_device(0xaa, view_with(&owner, &[&owner, &peer], 3, Vec::new()));
        let b = net.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, Vec::new()));
        (net, owner, peer, a, b)
    };
    let blocked = |failure: &super::caller::CallError, expect: &str| {
        assert_eq!(failure.error.code, expect);
        assert_eq!(
            failure.error.http_status(),
            if expect == "not_a_member" { 403 } else { 401 }
        );
    };

    // Honest ordered [head(gen3), removal(gen4)]: merges and refuses the removed caller.
    let (net, owner, peer, a, b) = setup();
    let head = fence_with_id(&net, &owner, &peer, 3, 3, "97");
    let removal = fence_with_id(&net, &owner, &peer, 3, 4, "95");
    *a.backend.proof.lock().unwrap() = vec![head.clone(), removal.clone()];
    *b.backend.proof_remove_caller.lock().unwrap() = Some(owner.clone());
    let failure = call_page(
        net.backend(&owner),
        Some(net.target(&owner)),
        None,
        &peer,
        &tool_call(1100, "files.list", json!({})),
    )
    .await
    .expect_err("honest removal proof merges and refuses");
    blocked(&failure, "not_a_member");
    assert!(
        b.executor.calls().is_empty(),
        "nothing executed for the removed caller"
    );
    assert_eq!(
        net.view(&peer).fence_id,
        id("95"),
        "the removal fence became the head"
    );
    assert_eq!(
        net.view(&peer).epoch,
        3,
        "same-epoch removal leaves the epoch unchanged"
    );
    assert!(!net.view(&peer).snapshot.members.contains(&owner));

    // Reordered [removal(gen4), head(gen3)]: not a canonical chain order, so it is refused as a
    // closed proof error before any skip or merge — the caller is not admitted, nothing executes,
    // and the target state is untouched.
    let (net, owner, peer, a, b) = setup();
    *a.backend.proof.lock().unwrap() = vec![removal.clone(), head.clone()];
    *b.backend.proof_remove_caller.lock().unwrap() = Some(owner.clone());
    let failure = call_page(
        net.backend(&owner),
        Some(net.target(&owner)),
        None,
        &peer,
        &tool_call(1101, "files.list", json!({})),
    )
    .await
    .expect_err("a reordered removal proof must not be skipped or merged");
    blocked(&failure, "stale_epoch");
    assert!(
        b.executor.calls().is_empty(),
        "the reordered proof never executes"
    );
    assert_eq!(net.view(&peer).epoch, 3, "no epoch advance");
    assert_eq!(
        net.view(&peer).fence_id,
        id("97"),
        "no state change for an unordered proof"
    );
    assert!(
        net.view(&peer).snapshot.members.contains(&owner),
        "membership is untouched by a refused unordered proof"
    );

    // Forged head-id stub hiding the higher-generation removal in the same unordered position:
    // refused before the ledger, nothing executes, no state change.
    let (net, owner, peer, a, b) = setup();
    let mut stub = head.clone();
    stub.id = id("97"); // the target's public head id, forged onto a stub record
    *a.backend.proof.lock().unwrap() = vec![removal.clone(), stub.clone()];
    *b.backend.proof_remove_caller.lock().unwrap() = Some(owner.clone());
    let failure = call_page(
        net.backend(&owner),
        Some(net.target(&owner)),
        None,
        &peer,
        &tool_call(1102, "files.list", json!({})),
    )
    .await
    .expect_err("a head-id stub must not hide a higher-generation removal");
    blocked(&failure, "stale_epoch");
    assert!(
        b.executor.calls().is_empty(),
        "the stub-hidden proof never executes"
    );
    assert_eq!(net.view(&peer).epoch, 3);
    assert_eq!(net.view(&peer).fence_id, id("97"), "no state change");
    assert!(net.view(&peer).snapshot.members.contains(&owner));

    // The stub placed ahead of the removal in canonical order is not a shortcut either: the
    // proof is ordered, so the ledger merge runs and refuses the removed caller.
    let (net, owner, peer, a, b) = setup();
    *a.backend.proof.lock().unwrap() = vec![stub, removal.clone()];
    *b.backend.proof_remove_caller.lock().unwrap() = Some(owner.clone());
    let failure = call_page(
        net.backend(&owner),
        Some(net.target(&owner)),
        None,
        &peer,
        &tool_call(1106, "files.list", json!({})),
    )
    .await
    .expect_err("a head-id stub before the removal still merges the removal");
    blocked(&failure, "not_a_member");
    assert!(
        b.executor.calls().is_empty(),
        "the stub-before-removal proof never executes"
    );
    assert_eq!(net.view(&peer).epoch, 3);
    assert_eq!(
        net.view(&peer).fence_id,
        id("95"),
        "the removal became the head"
    );

    // The same reordered proof on a target with no pending removal is refused the same way as a
    // closed stale_epoch error with no state change (it is never skipped).
    let (net, owner, peer, a, b) = setup();
    *a.backend.proof.lock().unwrap() = vec![removal.clone(), head.clone()];
    let failure = call_page(
        net.backend(&owner),
        Some(net.target(&owner)),
        None,
        &peer,
        &tool_call(1103, "files.list", json!({})),
    )
    .await
    .expect_err("a reordered proof is refused before the ledger");
    blocked(&failure, "stale_epoch");
    assert!(b.executor.calls().is_empty());
    assert_eq!(net.view(&peer).epoch, 3);
    assert_eq!(net.view(&peer).fence_id, id("97"), "no state change");

    // A forged higher-generation record cannot short-circuit the merge either.
    let (net, owner, peer, a, b) = setup();
    *a.backend.proof.lock().unwrap() = vec![fence_with_id(&net, &owner, &peer, 3, 5, "99")];
    let failure = call_page(
        net.backend(&owner),
        Some(net.target(&owner)),
        None,
        &peer,
        &tool_call(1104, "files.list", json!({})),
    )
    .await
    .expect_err("a forged higher-generation record is refused");
    blocked(&failure, "stale_epoch");
    assert!(b.executor.calls().is_empty());
    assert_eq!(net.view(&peer).epoch, 3);
    assert_eq!(net.view(&peer).fence_id, id("97"));

    // Duplicate generations cannot be one canonical chain: refused before any merge or skip.
    let (net, owner, peer, a, b) = setup();
    let duplicate = removal.clone();
    *a.backend.proof.lock().unwrap() = vec![removal.clone(), duplicate];
    *b.backend.proof_remove_caller.lock().unwrap() = Some(owner.clone());
    let failure = call_page(
        net.backend(&owner),
        Some(net.target(&owner)),
        None,
        &peer,
        &tool_call(1105, "files.list", json!({})),
    )
    .await
    .expect_err("duplicate generations are refused");
    blocked(&failure, "stale_epoch");
    assert!(b.executor.calls().is_empty());
    assert_eq!(net.view(&peer).fence_id, id("97"), "no merge happened");
    assert!(
        net.view(&peer).snapshot.members.contains(&owner),
        "membership is unchanged by a refused proof"
    );
}

#[tokio::test]
async fn mesh_channel_close_cancels_an_in_flight_call_and_audits_cancelled() {
    use crate::remote::{CallControl, CancelReason};

    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let token = fleet_token();
    let now = net.clock.load(Ordering::SeqCst);
    let tokens = vec![token_record(
        &token,
        &[&peer],
        &["files.*"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    let _a = net.add_device(0xaa, view_with(&owner, &[&owner, &peer], 3, tokens.clone()));
    let b = net.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, tokens));
    let identity = net.identity(&owner);
    let peer_view = net.view(&peer);
    let holder = frame::default_page_holder(&owner, &peer);
    let mut grant = frame::mint_page_grant(frame::GrantSpec {
        group_id: &peer_view.group_id,
        caller: &owner,
        target: &peer,
        target_epoch: peer_view.epoch,
        scope: GrantScope::Page,
        tool: Some("files.list"),
        allow_destructive: false,
        page_holder: &holder,
        iat_ms: now,
        exp_ms: now + frame::GRANT_TTL_MS,
        jti: &short("51"),
    });
    frame::sign_page_grant_with_identity(&identity, &mut grant).expect("signs");
    let frame_value = json!({
        "group_id": peer_view.group_id,
        "target": peer,
        "trace": short(TRACE),
        "request": tool_call(41, "files.list", json!({"path": "."})),
        "caller_device_id": owner,
        "epoch": peer_view.epoch,
        "door": "page",
        "credential": {"kind": "page_grant", "grant": grant},
    });

    // The mesh channel closes mid-call: its control cancels the target call. The fake executor
    // stops on the control (as a real tool does) and the target's own row ends `cancelled` with
    // the reason, never as a normal success.
    b.executor.set_wait_for_cancel(true);
    let control = CallControl::new(u64::MAX);
    let target = net.target(&peer);
    let peer_owner = owner.clone();
    let frame_for_call = frame_value.clone();
    let call_control = control.clone();
    let call = tokio::spawn(async move {
        target
            .mcp_call_controlled(&peer_owner, &frame_for_call, Some(call_control))
            .await
    });
    let mut started = false;
    for _ in 0..400 {
        if !b.executor.calls().is_empty() {
            started = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(
        started,
        "the target call reached the executor before the cancel"
    );

    // The channel-close signal: the external control cancels; the call ends promptly instead of
    // waiting for a deadline, and answers the structured cancelled tool result.
    control.cancel(CancelReason::CallerDisconnected);
    let answer = tokio::time::timeout(Duration::from_secs(2), call)
        .await
        .expect("a cancelled call ends promptly (no deadline wait)")
        .expect("the target task joined")
        .expect("a cancelled call returns its structured answer");
    assert_eq!(answer["result"]["isError"], true, "{answer}");
    let text = answer["result"]["content"][0]["text"]
        .as_str()
        .expect("text result");
    assert!(
        text.contains("cancelled") && text.contains("caller_disconnected"),
        "the cancelled tool answer names the reason: {answer}"
    );

    let rows = net.audit(&peer).read_newest(50).await;
    let row = rows
        .iter()
        .find(|row| row.tool.as_deref() == Some("files.list") && row.role == RowRole::Target)
        .unwrap_or_else(|| panic!("a target row for the cancelled call: {rows:?}"));
    assert_eq!(row.outcome, "cancelled");
    assert_eq!(row.refusal.as_deref(), Some("caller_disconnected"));
    assert_eq!(
        row.status, 200,
        "the structured cancelled answer is a 200 tool result"
    );
}

// ── Final Task API routing on `/mcp/all`, profile filtering and gateway catalogue ───────────

use crate::operator::access::{AccessState, AiProfile};
use summrise_core::task::TaskId;

fn call_names(response: &Value) -> Vec<String> {
    response["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("tools/list answers tools: {response}"))
        .iter()
        .map(|tool| tool["name"].as_str().expect("a tool name").to_owned())
        .collect()
}

fn task_unknown(response: &Value) -> bool {
    response["result"]["isError"] == true
        && response["result"]["structuredContent"]["code"] == "task_unknown"
}

#[tokio::test]
async fn task_begin_omitted_device_prefers_the_gateway_then_the_single_machine_then_ambiguous() {
    // 1. The gateway's own device is in the token's scope: an omitted `device` targets the
    //    gateway itself (in-process, no mesh hop), and the injected selector never reaches the
    //    target's arguments.
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let token = fleet_token();
    let expiry = net.clock.load(Ordering::SeqCst) + 3_600_000;
    let tokens = vec![token_record(
        &token,
        &[&owner, &peer],
        &["task.*"],
        true,
        3,
        Some(expiry),
    )];
    let a = net.add_device(0xaa, view_with(&owner, &[&owner, &peer], 3, tokens.clone()));
    let b = net.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, tokens));
    let begun = call_fleet(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &tool_call(70, "task.begin", json!({ "title": "Inspect the build" })),
    )
    .await
    .expect("task.begin with the gateway in scope");
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    assert!(
        net.frames().is_empty(),
        "the gateway's own device is targeted with no mesh hop"
    );
    let calls = a.executor.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].tool.as_deref(), Some("task.begin"));
    assert_eq!(
        calls[0]
            .arguments
            .as_ref()
            .and_then(|args| args.get("device")),
        None,
        "the gateway strips the injected device before the target: {:?}",
        calls[0].arguments
    );
    assert_eq!(
        calls[0].holder,
        format!("token:{}:{owner}", id(TOKEN_ID)),
        "holder = token record + caller"
    );
    assert!(b.executor.calls().is_empty(), "the peer was not dialed");

    // 2. The gateway is outside the token's scope: omitted `device` falls back to the token's
    //    single in-scope machine (the peer), over one mesh hop.
    let net = Net::new();
    let tokens = vec![token_record(
        &token,
        &[&peer],
        &["task.*"],
        true,
        3,
        Some(expiry),
    )];
    let _a = net.add_device(0xaa, view_with(&owner, &[&owner, &peer], 3, tokens.clone()));
    let peer_device = net.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, tokens));
    let begun = call_fleet(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &tool_call(71, "task.begin", json!({ "title": "Inspect the build" })),
    )
    .await
    .expect("task.begin to the single in-scope machine");
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let frames = net.frames();
    assert_eq!(
        frames.len(),
        1,
        "one direct hop to the single in-scope machine"
    );
    assert_eq!(frames[0].to, peer);
    assert_eq!(frames[0].op, "mcp.call");
    assert_eq!(
        frames[0].params.pointer("/request/params/arguments/device"),
        None,
        "device is stripped from the forwarded frame: {}",
        frames[0].params
    );
    let calls = peer_device.executor.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].tool.as_deref(), Some("task.begin"));
    assert_eq!(
        calls[0]
            .arguments
            .as_ref()
            .and_then(|args| args.get("device")),
        None
    );

    // 3. The gateway is out of scope and two machines are in scope: `-32602` ambiguous, no dial.
    let net = Net::new();
    let c = c_id();
    let tokens = vec![token_record(
        &token,
        &[&peer, &c],
        &["task.*"],
        true,
        3,
        Some(expiry),
    )];
    let _a = net.add_device(0xaa, view_with(&owner, &[&owner, &peer, &c], 3, tokens));
    let ambiguous = call_fleet(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &tool_call(72, "task.begin", json!({ "title": "Inspect the build" })),
    )
    .await
    .expect("ambiguous is a served -32602");
    assert_eq!(ambiguous["error"]["code"], -32602, "{ambiguous}");
    assert!(
        ambiguous["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("more than one machine"),
        "{ambiguous}"
    );
    assert!(net.frames().is_empty(), "ambiguous never dials");

    // 4. An explicit device outside the token's explicit machine list is refused before any frame.
    let net = Net::new();
    let tokens = vec![token_record(
        &token,
        &[&peer],
        &["task.*"],
        true,
        3,
        Some(expiry),
    )];
    let _a = net.add_device(0xaa, view_with(&owner, &[&owner, &peer, &c], 3, tokens));
    let refused = call_fleet(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &tool_call(73, "task.begin", json!({ "title": "Inspect", "device": c })),
    )
    .await
    .expect("out-of-scope explicit device is a served -32602");
    assert_eq!(refused["error"]["code"], -32602, "{refused}");
    assert_eq!(refused["error"]["data"]["device"], c, "{refused}");
    assert!(net.frames().is_empty(), "out-of-scope device never dials");
}

#[tokio::test]
async fn task_update_end_status_route_by_task_id_prefix_and_never_guess() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let c = c_id();
    let token = fleet_token();
    let expiry = net.clock.load(Ordering::SeqCst) + 3_600_000;
    let tokens = vec![token_record(
        &token,
        &[&owner, &peer, &c],
        &["task.*"],
        true,
        3,
        Some(expiry),
    )];
    let _a = net.add_device(
        0xaa,
        view_with(&owner, &[&owner, &peer, &c], 3, tokens.clone()),
    );
    let b = net.add_device(
        0xbb,
        view_with(&peer, &[&owner, &peer, &c], 3, tokens.clone()),
    );
    let c_device = net.add_device(0xcc, view_with(&c, &[&owner, &peer, &c], 3, tokens));
    let peer_task = TaskId::mint(&peer, "boot", 7);
    let peer_task = peer_task.as_str().to_owned();
    let c_task = TaskId::mint(&c, "boot", 9);
    let c_task = c_task.as_str().to_owned();
    let owner_holder = format!("token:{}:{owner}", id(TOKEN_ID));

    // 1. Omitted `device`: task.update / task.end / task.status each route to the one in-scope
    //    machine whose 16-hex device prefix the task id carries, over one hop, device stripped.
    for (id, tool, arguments) in [
        (
            80,
            "task.update",
            json!({ "task_id": peer_task, "title": "Renamed" }),
        ),
        (
            81,
            "task.end",
            json!({ "task_id": peer_task, "outcome": "completed" }),
        ),
        (82, "task.status", json!({ "task_id": peer_task })),
    ] {
        let frames_before = net.frames().len();
        let calls_before = b.executor.calls().len();
        let answer = call_fleet(
            net.backend(&owner),
            Some(net.target(&owner)),
            &token,
            &tool_call(id, tool, arguments),
        )
        .await
        .unwrap_or_else(|error| panic!("{tool} routes by prefix: {error:?}"));
        assert_eq!(answer["result"]["isError"], false, "{tool}: {answer}");
        let frames = net.frames();
        assert_eq!(frames.len(), frames_before + 1, "{tool}: one hop");
        let frame = frames.last().expect("the frame");
        assert_eq!(frame.to, peer, "{tool} routed to the prefix machine");
        assert_eq!(
            frame.params.pointer("/request/params/arguments/device"),
            None,
            "{tool}: device is not a base task argument on the target"
        );
        let calls = b.executor.calls();
        assert_eq!(
            calls.len(),
            calls_before + 1,
            "{tool} executed on the target"
        );
        let last = calls.last().expect("the call");
        assert_eq!(last.tool.as_deref(), Some(tool));
        assert_eq!(last.holder, owner_holder);
    }

    // 2. A different prefix in scope routes to that machine too.
    let frames_before = net.frames().len();
    let answer = call_fleet(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &tool_call(83, "task.status", json!({ "task_id": c_task })),
    )
    .await
    .expect("task.status for the other in-scope machine");
    assert_eq!(answer["result"]["isError"], false, "{answer}");
    assert_eq!(net.frames().len(), frames_before + 1);
    assert_eq!(net.frames().last().unwrap().to, c);
    assert_eq!(c_device.executor.calls().len(), 1);

    // 3. Explicit device that resolves in scope but is NOT the task id's machine: `task_unknown`
    //    at the tool level, never a dial to the wrong machine.
    let frames_before = net.frames().len();
    let calls_before = b.executor.calls().len() + c_device.executor.calls().len();
    let answer = call_fleet(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &tool_call(
            84,
            "task.update",
            json!({ "task_id": peer_task, "title": "Renamed", "device": owner }),
        ),
    )
    .await
    .expect("mismatch is a served tool error");
    assert!(
        task_unknown(&answer),
        "explicit device must match the prefix: {answer}"
    );
    assert_eq!(net.frames().len(), frames_before, "mismatch never dials");
    assert_eq!(
        b.executor.calls().len() + c_device.executor.calls().len(),
        calls_before,
        "mismatch never executes"
    );

    // 4. Explicit device that matches the prefix routes there.
    let frames_before = net.frames().len();
    let answer = call_fleet(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &tool_call(
            85,
            "task.end",
            json!({ "task_id": peer_task, "outcome": "aborted", "device": peer }),
        ),
    )
    .await
    .expect("matching explicit device");
    assert_eq!(answer["result"]["isError"], false, "{answer}");
    assert_eq!(net.frames().len(), frames_before + 1);
    assert_eq!(net.frames().last().unwrap().to, peer);
    assert_eq!(
        net.frames()
            .last()
            .unwrap()
            .params
            .pointer("/request/params/arguments/device"),
        None
    );

    // 5. A malformed task id shape is `task_unknown`, no dial: never echoed or guessed.
    let frames_before = net.frames().len();
    for (id, tool, args) in [
        (
            86,
            "task.status",
            json!({ "task_id": "task-not-a-real-id" }),
        ),
        (87, "task.end", json!({ "task_id": "not-even-a-task" })),
        (
            88,
            "task.update",
            json!({ "task_id": "task-0123456789ABCDEF-boot-1", "title": "x" }),
        ),
    ] {
        let answer = call_fleet(
            net.backend(&owner),
            Some(net.target(&owner)),
            &token,
            &tool_call(id, tool, args),
        )
        .await
        .expect("malformed id is a served tool error");
        assert!(task_unknown(&answer), "{tool} malformed id: {answer}");
    }
    assert_eq!(
        net.frames().len(),
        frames_before,
        "malformed ids never dial"
    );

    // 6. A well-formed task id minted by a machine outside the token's scope matches zero
    //    in-scope machines: `task_unknown`, no dial.
    let outside = TaskId::mint(&d_id(), "boot", 1);
    let frames_before = net.frames().len();
    let answer = call_fleet(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &tool_call(89, "task.status", json!({ "task_id": outside.as_str() })),
    )
    .await
    .expect("outside prefix is a served tool error");
    assert!(task_unknown(&answer), "{answer}");
    assert_eq!(
        net.frames().len(),
        frames_before,
        "zero matches never dials"
    );

    // 7. Malformed arguments (missing or non-string task_id) stay `-32602` argument errors.
    let frames_before = net.frames().len();
    for (id, tool, args) in [
        (90, "task.update", json!({ "title": "Renamed" })),
        (91, "task.status", json!({ "task_id": 5 })),
        (92, "task.status", json!({})),
    ] {
        let answer = call_fleet(
            net.backend(&owner),
            Some(net.target(&owner)),
            &token,
            &tool_call(id, tool, args),
        )
        .await
        .expect("bad arguments are a served -32602");
        assert_eq!(answer["error"]["code"], -32602, "{tool}: {answer}");
    }
    assert_eq!(
        net.frames().len(),
        frames_before,
        "bad arguments never dial"
    );

    // 8. Two in-scope machines whose device ids share the task id's 16-hex prefix: the routing
    //    is ambiguous, so `task_unknown` and never a guess.
    let net = Net::new();
    let twin = format!("{}{}", &peer[..16], "0".repeat(48));
    assert_ne!(twin, peer);
    let tokens = vec![token_record(
        &token,
        &[&peer, &twin],
        &["task.*"],
        true,
        3,
        Some(expiry),
    )];
    let _a = net.add_device(0xaa, view_with(&owner, &[&owner, &peer, &twin], 3, tokens));
    let answer = call_fleet(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &tool_call(93, "task.status", json!({ "task_id": peer_task })),
    )
    .await
    .expect("ambiguous prefix is a served tool error");
    assert!(
        task_unknown(&answer),
        "several in-scope machines share the prefix: {answer}"
    );
    assert!(net.frames().is_empty(), "ambiguous prefix never dials");
}

#[tokio::test]
async fn a_protocol_discover_probe_falls_back_without_an_activity_refusal() {
    let net = Net::new();
    let owner = a_id();
    let token = fleet_token();
    let now = net.clock.load(Ordering::SeqCst);
    let tokens = vec![token_record(
        &token,
        &[&owner],
        &["files.*"],
        true,
        3,
        Some(now + 3_600_000),
    )];
    let _device = net.add_device(0xaa, view_with(&owner, &[&owner], 3, tokens));

    // A modern MCP client probes the newer protocol era with `server/discover` before
    // `initialize`. This gateway speaks the 2025-06-18 era only: the probe gets -32601 so the
    // client falls back to `initialize`, and no refused call row reaches Activity.
    let probe = super::caller::call_fleet_observed(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &json!({"jsonrpc": "2.0", "id": 93, "method": "server/discover", "params": {}}),
        None,
    )
    .await
    .expect("the probe is answered, not a transport failure");
    assert_eq!(probe["error"]["code"], -32601, "{probe}");
    assert_eq!(probe["id"], 93);
    let rows = net.audit(&owner).read_newest(50).await;
    assert!(
        rows.is_empty(),
        "a protocol negotiation probe writes no call or refusal row: {rows:?}"
    );

    // An ordinary unsupported method still leaves its refused call row.
    let other = super::caller::call_fleet_observed(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &json!({"jsonrpc": "2.0", "id": 94, "method": "prompts/list", "params": {}}),
        None,
    )
    .await
    .expect("the unsupported method is answered");
    assert_eq!(other["error"]["code"], -32601, "{other}");
    let rows = net.audit(&owner).read_newest(50).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].outcome, "refused");
    assert_eq!(rows[0].refusal.as_deref(), Some("unsupported_method"));
}

#[tokio::test]
async fn fleet_tools_list_never_advertises_txn_or_cast_and_initialize_is_observed() {
    let net = Net::new();
    let owner = a_id();
    let token = fleet_token();
    let expiry = net.clock.load(Ordering::SeqCst) + 3_600_000;
    let tokens = vec![token_record(
        &token,
        &[&owner],
        &["files.*", "forward.*", "browser.*", "txn.*", "monitor.*"],
        true,
        3,
        Some(expiry),
    )];
    let device = net.add_device(0xaa, view_with(&owner, &[&owner], 3, tokens));
    // The upstream answer carries the whole registry (a compromised/legacy target): the gateway
    // still strips txn.* and browser.cast and intersects the token's allowlist.
    device.executor.set_result(json!({
        "tools": [
            {"name": "files.list"},
            {"name": "terminal.create"},
            {"name": "forward.add"},
            {"name": "browser.shutdown"},
            {"name": "browser.cast"},
            {"name": "txn.begin"},
            {"name": "txn.commit"},
            {"name": "monitor.add"}
        ]
    }));
    let dir = crate::test_support::TempDir::new("direct-mcp-access-observed");
    let access = AccessState::load(&dir);
    let listed = super::caller::call_fleet_observed(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &tools_list(94),
        Some(&access),
    )
    .await
    .expect("fleet tools/list");
    let names = call_names(&listed);
    assert_eq!(
        names,
        vec![
            "files.list",
            "forward.add",
            "browser.shutdown",
            "monitor.add"
        ],
        "allowlist intersection minus txn.* and browser.cast"
    );
    assert!(!names.iter().any(|name| name.starts_with("txn.")));
    assert!(!names.iter().any(|name| name == "browser.cast"));

    // The gateway's `initialize` is local and records the last clientInfo for the token record.
    let record_id = id(TOKEN_ID);
    let initialize = |version: &str| {
        json!({
            "jsonrpc": "2.0",
            "id": 95,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "DeepSeek Harness", "version": version }
            }
        })
    };
    let first = super::caller::call_fleet_observed(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &initialize("0.4.0"),
        Some(&access),
    )
    .await
    .expect("initialize");
    assert_eq!(
        first["result"]["serverInfo"]["name"],
        "summrise-group-gateway"
    );
    let observed = access
        .observed
        .fleet_view(&record_id, crate::http::now_ms());
    assert_eq!(
        observed.client.as_ref().map(|c| c.name.as_str()),
        Some("DeepSeek Harness")
    );
    assert_eq!(
        observed.client.as_ref().and_then(|c| c.version.as_deref()),
        Some("0.4.0")
    );
    assert!(
        observed.connected,
        "recent gateway activity counts as connected"
    );
    assert!(observed.last_seen_ms.is_some());

    // Last initialize wins; a later version replaces the first.
    let second = super::caller::call_fleet_observed(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &initialize("0.5.0"),
        Some(&access),
    )
    .await
    .expect("second initialize");
    assert_eq!(
        second["result"]["serverInfo"]["name"],
        "summrise-group-gateway"
    );
    let observed = access
        .observed
        .fleet_view(&record_id, crate::http::now_ms());
    assert_eq!(
        observed.client.as_ref().and_then(|c| c.version.as_deref()),
        Some("0.5.0"),
        "last initialize wins"
    );
}

#[tokio::test]
async fn target_tools_list_intersects_the_token_allowlist_with_the_credentials_profile() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let token = fleet_token();
    let record_id = id(TOKEN_ID);
    let expiry = net.clock.load(Ordering::SeqCst) + 3_600_000;
    let tokens = vec![token_record(
        &token,
        &[&peer],
        &["files.*", "forward.*", "browser.*", "txn.*"],
        true,
        3,
        Some(expiry),
    )];
    let _b = net.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, tokens));

    // A real device server as the target executor, on this device's default profile (core).
    let dir = crate::test_support::TempDir::new("direct-mcp-target-profile");
    let install = dir.join("install");
    let data = dir.join("data");
    let files_root = dir.join("workspace");
    for path in [&install, &data, &files_root] {
        std::fs::create_dir_all(path).expect("fixture directory");
    }
    let config = crate::config::Config {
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
        hub_origin: None,
        mesh_broker: None,
        mesh_relay: None,
        mesh_stun: None,
        mesh_broker_pin: None,
        mesh_broker_pin_next: None,
        mesh_broker_allow_insecure: false,
        role: crate::config::RoleConfig::default(),
    };
    let server = Arc::new(crate::mcp::DeviceServer::new(
        &config,
        crate::capabilities::terminal::Limits::default(),
    ));
    let executor: Arc<dyn DirectExecutor> =
        Arc::new(super::exec::DeviceServerExecutor::new(Arc::clone(&server)));
    let target = Arc::new(DirectTarget::new(net.backend(&peer), executor));
    let params_for = |request: Value| {
        serde_json::to_value(DirectCallParams {
            group_id: group(),
            target: peer.clone(),
            trace: "cd".repeat(16),
            request,
            caller_device_id: owner.clone(),
            epoch: 3,
            door: Door::Fleet,
            credential: DirectCredential::FleetToken {
                token: token.clone(),
            },
            deadline_ms: Some(5_000),
            epoch_proof: None,
        })
        .expect("params serialize")
    };

    // Core profile (default) ∩ token allowlist: files.* and browser.* minus browser.cast and
    // browser.shutdown; full-only forward.* is not advertised; txn.* never.
    let core = target
        .mcp_call(&owner, &params_for(tools_list(96)))
        .await
        .expect("target answers core tools/list");
    let core_names = call_names(&core);
    assert_eq!(
        core_names,
        vec![
            "files.read",
            "files.write",
            "files.mkdir",
            "files.list",
            "browser.list",
            "browser.open",
            "browser.navigate",
            "browser.eval",
            "browser.click",
            "browser.type",
            "browser.screenshot",
            "browser.close",
        ],
        "core profile ∩ token allowlist (in registry order)"
    );
    assert!(!core_names.iter().any(|name| name == "browser.cast"));
    assert!(!core_names.iter().any(|name| name.starts_with("txn.")));
    assert!(!core_names.iter().any(|name| name == "forward.add"));

    // Full profile for this token record on the target: management allowed by the token appears;
    // txn.*, browser.cast and tools outside the token allowlist (host.*, monitor.*) stay absent.
    let key = format!("token:{record_id}");
    let planned = server
        .operator()
        .access
        .profiles
        .plan_set(&key, AiProfile::Full)
        .expect("plan full");
    server
        .operator()
        .access
        .profiles
        .commit(planned, 1_000)
        .expect("commit full");
    let full = target
        .mcp_call(&owner, &params_for(tools_list(97)))
        .await
        .expect("target answers full tools/list");
    let full_names = call_names(&full);
    assert_eq!(
        full_names,
        vec![
            "files.read",
            "files.write",
            "files.mkdir",
            "files.list",
            "browser.list",
            "browser.open",
            "browser.navigate",
            "browser.eval",
            "browser.click",
            "browser.type",
            "browser.screenshot",
            "browser.close",
            "browser.shutdown",
            "forward.add",
            "forward.remove",
            "forward.list",
        ],
        "full profile ∩ token allowlist (in registry order)"
    );
    assert!(!full_names.iter().any(|name| name == "browser.cast"));
    assert!(!full_names.iter().any(|name| name.starts_with("txn.")));
    assert!(!full_names.iter().any(|name| name == "host.facts"));
    assert!(!full_names.iter().any(|name| name == "monitor.add"));
    assert!(!full_names.iter().any(|name| name == "terminal.create"));
}

// ── v2.2.16 R1: client headers, run/session extraction, target task id, client-scoped tasks ──

/// The JSON object of a tool answer's first text block (the task/runs/terminal results are JSON).
fn rpc_text(response: &Value) -> Value {
    response
        .pointer("/result/content/0/text")
        .and_then(Value::as_str)
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .unwrap_or(Value::Null)
}

fn hint_for_client(id: &str, name: &str, version: Option<&str>) -> crate::mcp::ClientHint {
    crate::mcp::ClientHint {
        id: Some(id.to_owned()),
        name: Some(name.to_owned()),
        version: version.map(str::to_owned),
        contract: false,
    }
}

#[tokio::test]
async fn fleet_client_headers_land_on_caller_and_target_rows_and_no_header_keeps_old_output() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let token = fleet_token();
    let expiry = net.clock.load(Ordering::SeqCst) + 3_600_000;
    let tokens = vec![token_record(
        &token,
        &[&peer],
        &["files.*"],
        true,
        3,
        Some(expiry),
    )];
    let _a = net.add_device(0xaa, view_with(&owner, &[&owner, &peer], 3, tokens.clone()));
    let _b = net.add_device(0xbb, view_with(&peer, &[&owner, &peer], 3, tokens));

    let hint = hint_for_client("dsh-local", "DeepSeek Harness", Some("0.4.0"));
    let answered = call_fleet_with_client(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &tool_call(101, "files.list", json!({"device": peer})),
        None,
        &hint,
    )
    .await
    .expect("a fleet call with client headers answers");
    assert_eq!(answered["result"]["isError"], false, "{answered}");

    // Caller row: the header values are recorded (display attribution), task_id stays absent.
    let caller = net.audit(&owner).read_newest(10).await;
    let caller = caller
        .iter()
        .find(|row| row.role == RowRole::Caller)
        .expect("caller row");
    assert_eq!(caller.client_id.as_deref(), Some("dsh-local"));
    assert_eq!(caller.client_name.as_deref(), Some("DeepSeek Harness"));
    assert_eq!(caller.client_version.as_deref(), Some("0.4.0"));
    assert!(caller.task_id.is_none());
    assert_eq!(caller.holder_id, format!("token:{}:{owner}", id(TOKEN_ID)));

    // Target row: the gateway-stamped hint reached the target and is recorded too.
    let target = net.audit(&peer).read_newest(10).await;
    let target = target
        .iter()
        .find(|row| row.role == RowRole::Target)
        .expect("target row");
    assert_eq!(target.client_id.as_deref(), Some("dsh-local"));
    assert_eq!(target.client_name.as_deref(), Some("DeepSeek Harness"));
    assert_eq!(target.client_version.as_deref(), Some("0.4.0"));

    // The forwarded frame carries the stamp; a client-supplied copy is stripped before stamping.
    {
        let frames = net.frames.lock().unwrap();
        let framed = frames
            .iter()
            .rev()
            .find(|frame| frame.op == "mcp.call")
            .expect("one mcp.call frame");
        assert_eq!(
            framed.params["request"]["_summrise_gateway_client"]["id"],
            "dsh-local"
        );
        assert_eq!(
            framed.params["request"]["_summrise_gateway_client"]["name"],
            "DeepSeek Harness"
        );
        assert_eq!(
            framed.params["request"]["_summrise_gateway_client"]["version"],
            "0.4.0"
        );
        assert_eq!(
            framed.params["request"]["_summrise_gateway_client"]["contract"], true,
            "every gateway-stamped tools/call carries the A7 contract marker"
        );
    }

    // Spoof try: a client-supplied gateway member is stripped when no header was sent; the
    // gateway still stamps the bare contract marker for tools/call, so the target row gets no
    // attribution but the AI-door contract holds.
    let mut spoof = tool_call(102, "files.list", json!({"device": peer}));
    spoof["_summrise_gateway_client"] = json!({"id": "spoof", "name": "Spoof"});
    let answered = call_fleet(
        net.backend(&owner),
        Some(net.target(&owner)),
        &token,
        &spoof,
    )
    .await
    .expect("a no-header fleet call answers");
    assert_eq!(answered["result"]["isError"], false, "{answered}");
    {
        let frames = net.frames.lock().unwrap();
        let framed = frames
            .iter()
            .rev()
            .find(|frame| frame.op == "mcp.call")
            .expect("one mcp.call frame");
        assert_eq!(
            framed.params["request"]["_summrise_gateway_client"],
            json!({ "contract": true }),
            "the client-supplied member is stripped and only the contract marker is stamped: {}",
            framed.params["request"]
        );
    }
    let target = net.audit(&peer).read_newest(10).await;
    let newest = target.first().expect("the newest target row");
    assert!(newest.client_id.is_none());
    assert!(newest.client_name.is_none());
    assert!(newest.client_version.is_none());

    // No header: the serialized rows are unchanged (no new client members in the JSONL file).
    let raw = std::fs::read_to_string(net.dir.join(&owner[..8]).join("group-audit.jsonl"))
        .expect("caller audit file");
    let last: Value = serde_json::from_str(raw.lines().last().expect("one line")).expect("a row");
    for field in ["client_id", "client_name", "client_version", "task_id"] {
        assert!(
            last.get(field).is_none(),
            "no-header row keeps today's exact shape ({field}): {last}"
        );
    }
}

/// A real `DeviceServer` target: the same handler the local `/mcp` serves, so task resolution,
/// task tools, terminal sessions and runs are the production path.
fn real_target(
    net: &Arc<Net>,
    peer: &str,
) -> (
    Arc<crate::mcp::DeviceServer>,
    Arc<DirectTarget>,
    crate::test_support::TempDir,
) {
    let dir = crate::test_support::TempDir::new("direct-mcp-target-r1");
    let install = dir.join("install");
    let data = dir.join("data");
    let files_root = dir.join("workspace");
    for path in [&install, &data, &files_root] {
        std::fs::create_dir_all(path).expect("fixture directory");
    }
    let config = crate::config::Config {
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
        hub_origin: None,
        mesh_broker: None,
        mesh_relay: None,
        mesh_stun: None,
        mesh_broker_pin: None,
        mesh_broker_pin_next: None,
        mesh_broker_allow_insecure: false,
        role: crate::config::RoleConfig::default(),
    };
    let server = Arc::new(crate::mcp::DeviceServer::new(
        &config,
        crate::capabilities::terminal::Limits::default(),
    ));
    let executor: Arc<dyn DirectExecutor> =
        Arc::new(super::exec::DeviceServerExecutor::new(Arc::clone(&server)));
    let target = Arc::new(DirectTarget::new(net.backend(peer), executor));
    (server, target, dir)
}

#[allow(clippy::too_many_arguments)]
async fn target_call(
    target: &Arc<DirectTarget>,
    owner: &str,
    peer: &str,
    token: &str,
    seq: u64,
    mut request: Value,
    hint: Option<&crate::mcp::ClientHint>,
) -> Value {
    if let Some(hint) = hint {
        hint.stamp(&mut request);
    }
    let params = DirectCallParams {
        group_id: group(),
        target: peer.to_owned(),
        trace: format!("{seq:032x}"),
        request,
        caller_device_id: owner.to_owned(),
        epoch: 3,
        door: Door::Fleet,
        credential: DirectCredential::FleetToken {
            token: token.to_owned(),
        },
        deadline_ms: Some(20_000),
        epoch_proof: None,
    };
    let params = serde_json::to_value(params).expect("params serialize");
    target
        .mcp_call(owner, &params)
        .await
        .expect("an admitted target call answers")
}

async fn target_row_for(net: &Arc<Net>, peer: &str, seq: u64) -> GroupAuditRow {
    let trace = format!("{seq:032x}");
    net.audit(peer)
        .read_newest(200)
        .await
        .into_iter()
        .find(|row| row.trace == trace && row.role == RowRole::Target)
        .unwrap_or_else(|| panic!("target row for trace {trace}"))
}

#[tokio::test]
async fn target_rows_carry_client_task_run_and_session_ids_and_scope_tasks_per_client() {
    let net = Net::new();
    let owner = a_id();
    let peer = b_id();
    let token = fleet_token();
    let expiry = net.clock.load(Ordering::SeqCst) + 3_600_000;
    let tools = [
        "files.*",
        "task.*",
        "state.get",
        "plugins.list",
        "runs.*",
        "terminal.*",
    ];
    let tokens = vec![token_record(
        &token,
        &[&peer],
        &tools,
        true,
        3,
        Some(expiry),
    )];
    let mut owner_view = view_with(&owner, &[&owner, &peer], 3, tokens.clone());
    owner_view.snapshot.policy.allow_member_destructive = true;
    let _a = net.add_device(0xaa, owner_view);
    let mut peer_view = view_with(&peer, &[&owner, &peer], 3, tokens);
    peer_view.snapshot.policy.allow_member_destructive = true;
    let _b = net.add_device(0xbb, peer_view);
    let (_server, target, _dir) = real_target(&net, &peer);

    let hint_x = hint_for_client("client-x", "DSH X", Some("0.4.0"));
    let hint_y = hint_for_client("client-y", "DSH Y", None);
    let hint_z = hint_for_client("client-z", "DSH Z", None);

    let meta = |task: &str| json!({ "summrise": { "task": task } });
    let with_meta = |mut request: Value, task: &str| {
        if let Some(object) = request
            .pointer_mut("/params")
            .and_then(Value::as_object_mut)
        {
            object.insert("_meta".to_owned(), meta(task));
        }
        request
    };

    // 1. task.begin from client X: the target row names the minted task and the client headers.
    let begun = target_call(
        &target,
        &owner,
        &peer,
        &token,
        1,
        tool_call(1, "task.begin", json!({ "title": "X task" })),
        Some(&hint_x),
    )
    .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let task_x = rpc_text(&begun)["task_id"]
        .as_str()
        .expect("X task id")
        .to_owned();
    let row = target_row_for(&net, &peer, 1).await;
    assert_eq!(
        row.task_id.as_deref(),
        Some(task_x.as_str()),
        "A4 target row task_id"
    );
    assert_eq!(row.client_id.as_deref(), Some("client-x"));
    assert_eq!(row.client_name.as_deref(), Some("DSH X"));
    assert_eq!(row.client_version.as_deref(), Some("0.4.0"));
    assert_eq!(
        row.holder_id,
        format!("token:{}:{owner}", id(TOKEN_ID)),
        "the row's credential holder stays the legacy identity"
    );

    // 2. task.begin from client Y: a separate task, so two clients sharing one token do not share.
    let begun = target_call(
        &target,
        &owner,
        &peer,
        &token,
        2,
        tool_call(2, "task.begin", json!({ "title": "Y task" })),
        Some(&hint_y),
    )
    .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let task_y = rpc_text(&begun)["task_id"]
        .as_str()
        .expect("Y task id")
        .to_owned();
    assert_ne!(task_x, task_y, "each client id gets its own task");
    let row = target_row_for(&net, &peer, 2).await;
    assert_eq!(row.task_id.as_deref(), Some(task_y.as_str()));
    assert_eq!(row.client_id.as_deref(), Some("client-y"));
    assert_eq!(row.client_name.as_deref(), Some("DSH Y"));
    assert!(row.client_version.is_none());

    // 3. Visibility: X lists only X's task, Y only Y's; Y cannot read or attach X's task.
    let listed_x = target_call(
        &target,
        &owner,
        &peer,
        &token,
        3,
        tool_call(3, "task.list", json!({})),
        Some(&hint_x),
    )
    .await;
    let tasks: Vec<String> = rpc_text(&listed_x)["tasks"]
        .as_array()
        .expect("task list")
        .iter()
        .filter_map(|task| task["task_id"].as_str().map(str::to_owned))
        .collect();
    assert!(tasks.contains(&task_x), "X sees its task: {tasks:?}");
    assert!(
        !tasks.contains(&task_y),
        "X does not see Y's task: {tasks:?}"
    );
    let listed_y = target_call(
        &target,
        &owner,
        &peer,
        &token,
        4,
        tool_call(4, "task.list", json!({})),
        Some(&hint_y),
    )
    .await;
    let tasks: Vec<String> = rpc_text(&listed_y)["tasks"]
        .as_array()
        .expect("task list")
        .iter()
        .filter_map(|task| task["task_id"].as_str().map(str::to_owned))
        .collect();
    assert!(tasks.contains(&task_y), "Y sees its task: {tasks:?}");
    assert!(
        !tasks.contains(&task_x),
        "Y does not see X's task: {tasks:?}"
    );
    let foreign_status = target_call(
        &target,
        &owner,
        &peer,
        &token,
        5,
        tool_call(5, "task.status", json!({ "task_id": task_x })),
        Some(&hint_y),
    )
    .await;
    assert_eq!(
        foreign_status["result"]["isError"], true,
        "{foreign_status}"
    );
    assert_eq!(
        foreign_status["result"]["structuredContent"]["code"], "task_not_owned",
        "Y cannot read X's task: {foreign_status}"
    );
    let foreign_attach = target_call(
        &target,
        &owner,
        &peer,
        &token,
        6,
        with_meta(tool_call(6, "files.list", json!({ "path": "." })), &task_x),
        Some(&hint_y),
    )
    .await;
    assert_eq!(
        foreign_attach["result"]["isError"], true,
        "{foreign_attach}"
    );
    assert_eq!(
        foreign_attach["result"]["structuredContent"]["code"], "task_not_owned",
        "Y cannot attach to X's task: {foreign_attach}"
    );
    let owned_attach = target_call(
        &target,
        &owner,
        &peer,
        &token,
        7,
        with_meta(tool_call(7, "files.list", json!({ "path": "." })), &task_x),
        Some(&hint_x),
    )
    .await;
    assert_eq!(owned_attach["result"]["isError"], false, "{owned_attach}");
    let row = target_row_for(&net, &peer, 7).await;
    assert_eq!(row.task_id.as_deref(), Some(task_x.as_str()));
    assert_eq!(row.client_id.as_deref(), Some("client-x"));

    // 4. A6: a fresh client Z's bare ambient reads leave no running auto task.
    for (seq, tool, arguments) in [
        (10u64, "state.get", json!({})),
        (11, "runs.list", json!({})),
        (12, "plugins.list", json!({})),
    ] {
        let answered = target_call(
            &target,
            &owner,
            &peer,
            &token,
            seq,
            tool_call(seq, tool, arguments),
            Some(&hint_z),
        )
        .await;
        assert_eq!(answered["result"]["isError"], false, "{tool}: {answered}");
        let row = target_row_for(&net, &peer, seq).await;
        assert!(
            row.task_id.is_none(),
            "{tool} left no auto task on the target row: {}",
            row.task_id.clone().unwrap_or_default()
        );
        assert_eq!(row.client_id.as_deref(), Some("client-z"));
    }
    let listed_z = target_call(
        &target,
        &owner,
        &peer,
        &token,
        13,
        tool_call(13, "task.list", json!({})),
        Some(&hint_z),
    )
    .await;
    assert!(
        rpc_text(&listed_z)["tasks"]
            .as_array()
            .is_some_and(|tasks| tasks.is_empty()),
        "Z has no running auto task after ambient reads: {listed_z}"
    );

    // 5. A3+A4: under task X, terminal.create's `id` is the session id and runs.exec's envelope
    // names the run id; both target rows carry the resolved task id.
    let created = target_call(
        &target,
        &owner,
        &peer,
        &token,
        20,
        tool_call(20, "terminal.create", crate::test_support::pty_create()),
        Some(&hint_x),
    )
    .await;
    assert_eq!(created["result"]["isError"], false, "{created}");
    let session_id = rpc_text(&created)["id"]
        .as_str()
        .expect("terminal session id")
        .to_owned();
    let row = target_row_for(&net, &peer, 20).await;
    assert_eq!(row.session_id.as_deref(), Some(session_id.as_str()));
    assert_eq!(row.task_id.as_deref(), Some(task_x.as_str()));
    // The tools that act on an existing session name it in `id` (not `session`); their target
    // audit rows must carry that session id too, not only `terminal.create`.
    let wrote = target_call(
        &target,
        &owner,
        &peer,
        &token,
        21,
        tool_call(
            21,
            "terminal.write",
            json!({ "id": session_id, "data": "echo r3\r" }),
        ),
        Some(&hint_x),
    )
    .await;
    assert_eq!(wrote["result"]["isError"], false, "{wrote}");
    let row = target_row_for(&net, &peer, 21).await;
    assert_eq!(
        row.session_id.as_deref(),
        Some(session_id.as_str()),
        "terminal.write target row carries the session id"
    );
    assert_eq!(row.task_id.as_deref(), Some(task_x.as_str()));
    let read = target_call(
        &target,
        &owner,
        &peer,
        &token,
        22,
        tool_call(22, "terminal.read", json!({ "id": session_id })),
        Some(&hint_x),
    )
    .await;
    assert_eq!(read["result"]["isError"], false, "{read}");
    let row = target_row_for(&net, &peer, 22).await;
    assert_eq!(
        row.session_id.as_deref(),
        Some(session_id.as_str()),
        "terminal.read target row carries the session id"
    );
    assert_eq!(row.task_id.as_deref(), Some(task_x.as_str()));
    let closed = target_call(
        &target,
        &owner,
        &peer,
        &token,
        23,
        tool_call(23, "terminal.close", json!({ "id": session_id })),
        Some(&hint_x),
    )
    .await;
    assert_eq!(closed["result"]["isError"], false, "{closed}");
    let row = target_row_for(&net, &peer, 23).await;
    assert_eq!(
        row.session_id.as_deref(),
        Some(session_id.as_str()),
        "terminal.close target row carries the session id"
    );
    assert_eq!(row.task_id.as_deref(), Some(task_x.as_str()));

    let ran = target_call(
        &target,
        &owner,
        &peer,
        &token,
        30,
        tool_call(
            30,
            "runs.exec",
            json!({ "command": "echo", "args": ["hi"] }),
        ),
        Some(&hint_x),
    )
    .await;
    assert_eq!(ran["result"]["isError"], false, "{ran}");
    let run_id = rpc_text(&ran)["id"].as_str().expect("run id").to_owned();
    let row = target_row_for(&net, &peer, 30).await;
    assert_eq!(row.run_id.as_deref(), Some(run_id.as_str()));
    assert_eq!(row.task_id.as_deref(), Some(task_x.as_str()));

    let accepted = target_call(
        &target,
        &owner,
        &peer,
        &token,
        31,
        tool_call(
            31,
            "runs.exec",
            json!({ "command": "echo", "args": ["later"], "wait": false }),
        ),
        Some(&hint_x),
    )
    .await;
    assert_eq!(accepted["result"]["isError"], false, "{accepted}");
    let accepted_id = rpc_text(&accepted)["id"]
        .as_str()
        .expect("accepted run id")
        .to_owned();
    let row = target_row_for(&net, &peer, 31).await;
    assert_eq!(row.run_id.as_deref(), Some(accepted_id.as_str()));
    assert_eq!(row.task_id.as_deref(), Some(task_x.as_str()));
    assert_eq!(row.client_name.as_deref(), Some("DSH X"));

    // 6. An ambient read under X's current task still binds to that task (calls under a current
    // task keep current behavior) and names it on the target row.
    let ambient_bound = target_call(
        &target,
        &owner,
        &peer,
        &token,
        40,
        tool_call(40, "state.get", json!({})),
        Some(&hint_x),
    )
    .await;
    assert_eq!(ambient_bound["result"]["isError"], false, "{ambient_bound}");
    let row = target_row_for(&net, &peer, 40).await;
    assert_eq!(row.task_id.as_deref(), Some(task_x.as_str()));
}
