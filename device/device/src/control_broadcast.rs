//! M5 P7: the hub's control-state broadcast over the mesh.
//!
//! A hub is the workspace's control authority, and a node learns the current epoch from the
//! hub's signed control facts. This module is the `ControlFactSink` delivery half: every signed
//! epoch fact the control role publishes (at boot, after a bump/removal, and the current fact
//! re-sent on a heartbeat) is dialed to each registered node over the mesh on the hub's own
//! serving session and delivered as a control-only `{control, subkey}` frame. No route and no
//! grant are required: the fact is signed by the epoch subkey and verified by the node's one
//! admission pass (`Admitted::Control`), which confirms the workspace pin without an answer, a
//! refusal audit row or a journal row.
//!
//! The hub's serving session is the one the mesh link already joined; the broadcaster reads its
//! `DialHandle` from the published [`DialSlot`] rather than joining a second session under the
//! hub identity (a second join would replace the hub's rendezvous candidate and make the hub
//! unreachable for inbound dials). When the serving task re-joins after a failure, the slot
//! publishes a new generation and the broadcaster follows it.
//!
//! Only epoch facts travel this path: the control-only frame shape the node's mesh admission
//! reads. Revocation snapshots are the console channel's fact (their mesh delivery is not part
//! of P7). A fact that cannot be delivered is retried on the short retry interval; when no node
//! answers yet (a node that has not joined/reconnected) the current epoch fact is retried and
//! also re-sent on every heartbeat, so a reconnecting node learns the current epoch without a
//! new bump.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use summrise_control::role::{ControlFact, ControlFactKind, ControlRole};
use summrise_mesh::{Channel, DialHandle, Frame, Kind};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};
use tokio::task::JoinHandle;

use crate::hub::PendingFactSink;
use crate::mesh::DialSlot;

/// How often the hub re-broadcasts the current epoch fact after a clean round.
///
/// This is the reconnect heartbeat: a node that was offline at boot (or restarted) learns the
/// current epoch on its next join even when no bump happened. Five seconds is one small signed
/// frame per registered node per tick; a node already at the confirmed epoch confirms nothing
/// and writes nothing.
const HEARTBEAT: Duration = Duration::from_secs(5);

/// How soon a round with an undelivered peer is retried before the heartbeat resumes. This is
/// what turns a reconnect into a sub-second delivery once the node is reachable again.
const RETRY: Duration = Duration::from_millis(500);

/// The per-peer dial budget: a punch plus the QUIC handshake. A peer that cannot be reached in
/// this window is retried on the next round; the broadcast worker never blocks forever on one
/// registered node.
const DIAL_TIMEOUT: Duration = Duration::from_secs(8);

/// The mesh broadcast attached to a hub's control role for the life of the serving process.
///
/// Dropping the handle aborts the worker; the pending sink keeps the last published facts.
pub(crate) struct ControlBroadcast {
    task: JoinHandle<()>,
}

impl Drop for ControlBroadcast {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Start the mesh control broadcast over `role`'s published epoch facts and flush the facts
/// already waiting in `pending` (the boot fact).
///
/// The caller passes the same [`DialSlot`] the mesh serving task publishes its `DialHandle`
/// into. Must be called inside the serving runtime (it spawns the worker).
pub(crate) fn attach(
    role: Arc<ControlRole>,
    pending: &Arc<PendingFactSink>,
    dial_slot: DialSlot,
) -> ControlBroadcast {
    let (sender, receiver) = unbounded_channel();
    pending.attach_broadcast(sender);
    let task = tokio::spawn(run(role, dial_slot, receiver));
    ControlBroadcast { task }
}

/// The one worker loop: send queued facts, else the current epoch on the heartbeat/retry tick.
async fn run(role: Arc<ControlRole>, dial_slot: DialSlot, mut rx: UnboundedReceiver<ControlFact>) {
    let mut worker = Worker {
        role,
        dial_slot,
        channels: HashMap::new(),
        generation: 0,
        next_id: 1,
        missing_session: false,
        last_round_failed: false,
    };
    loop {
        let wait = if worker.last_round_failed {
            RETRY
        } else {
            HEARTBEAT
        };
        let frames = tokio::select! {
            first = rx.recv() => {
                let Some(first) = first else { break };
                let mut frames = Vec::new();
                if first.kind == ControlFactKind::Epoch {
                    frames.push(first.frame);
                }
                // Drain facts published in the same burst (a removal publishes its revocation
                // fact and then its epoch fact) into one dial round.
                while let Ok(fact) = rx.try_recv() {
                    if fact.kind == ControlFactKind::Epoch {
                        frames.push(fact.frame);
                    }
                }
                frames
            }
            _ = tokio::time::sleep(wait) => current_epoch_frame(&worker.role).into_iter().collect(),
        };
        if frames.is_empty() {
            // Nothing epoch-bearing to send (a revocation-only fact, or no signed epoch frame):
            // keep waiting on the heartbeat schedule rather than spinning on the retry one.
            worker.last_round_failed = false;
            continue;
        }
        worker.last_round_failed = !worker.deliver(&frames).await;
    }
}

/// The broadcast worker's live state: the serving session generation it is dialing under and
/// the channels it keeps open per node.
struct Worker {
    role: Arc<ControlRole>,
    dial_slot: DialSlot,
    /// One kept-open channel per peer, so a heartbeat reuses the connection instead of opening
    /// a fresh one; a send failure drops it and re-dials once.
    channels: HashMap<String, Channel>,
    /// The serving session generation the channels were dialed under; a re-join invalidates
    /// every channel at once.
    generation: u64,
    next_id: u64,
    /// The last round failed, so the loop retries on [`RETRY`] instead of [`HEARTBEAT`].
    last_round_failed: bool,
    /// Logged the "no mesh session yet" case once, so a hub whose mesh is disabled does not
    /// repeat the same line twice a second.
    missing_session: bool,
}

impl Worker {
    /// Deliver `frames` to every registered node but the hub itself. `true` when every node
    /// took the frames (or there are no nodes); `false` asks for a retry.
    async fn deliver(&mut self, frames: &[String]) -> bool {
        let payloads: Vec<Value> = frames
            .iter()
            .filter_map(|frame| serde_json::from_str(frame).ok())
            .collect();
        if payloads.is_empty() {
            return true;
        }
        let peers = peer_ids(&self.role);
        if peers.is_empty() {
            return true;
        }
        let (generation, handle) = self.dial_slot.snapshot();
        let Some(handle) = handle else {
            if !self.missing_session {
                eprintln!(
                    "summrise-device: control broadcast waits for the mesh serving session (generation {generation})"
                );
                self.missing_session = true;
            }
            self.channels.clear();
            return false;
        };
        self.missing_session = false;
        if self.generation != generation {
            // The serving task re-joined: channels dialed under the previous session are dead.
            self.channels.clear();
            self.generation = generation;
        }
        self.channels.retain(|peer, _| peers.contains(peer));
        let now = crate::http::now_ms().max(0) as u64;
        let mut all_delivered = true;
        for peer in &peers {
            if !self.deliver_to(&handle, peer, &payloads, now).await {
                all_delivered = false;
            }
        }
        all_delivered
    }

    /// Send `payloads` to one node: reuse its kept channel when it works, otherwise dial and
    /// send once. A failed send drops the stale channel and retries on a fresh dial; the next
    /// round retries if even that fails.
    async fn deliver_to(
        &mut self,
        handle: &DialHandle,
        peer: &str,
        payloads: &[Value],
        now: u64,
    ) -> bool {
        if let Some(mut channel) = self.channels.remove(peer) {
            if self.send_all(&mut channel, payloads).await {
                self.channels.insert(peer.to_owned(), channel);
                return true;
            }
            // The kept channel is stale (the node restarted or went away): dial fresh below.
        }
        match self.open(handle, peer, now).await {
            Ok(mut channel) => {
                if self.send_all(&mut channel, payloads).await {
                    self.channels.insert(peer.to_owned(), channel);
                    true
                } else {
                    eprintln!("summrise-device: control broadcast could not send to {peer}");
                    false
                }
            }
            Err(detail) => {
                eprintln!("summrise-device: control broadcast could not reach {peer}: {detail}");
                false
            }
        }
    }

    /// Dial one peer with the broadcast budget.
    async fn open(&mut self, handle: &DialHandle, peer: &str, now: u64) -> Result<Channel, String> {
        match tokio::time::timeout(DIAL_TIMEOUT, handle.dial(peer, now)).await {
            Ok(Ok(channel)) => Ok(channel),
            Ok(Err(error)) => Err(error.to_string()),
            Err(_) => Err("dial timed out".to_owned()),
        }
    }

    /// Write every signed frame on one channel.
    async fn send_all(&mut self, channel: &mut Channel, payloads: &[Value]) -> bool {
        for payload in payloads {
            let frame = Frame {
                kind: Kind::Req,
                id: self.next_id,
                payload: payload.clone(),
            };
            self.next_id = self.next_id.wrapping_add(1);
            if channel.send_frame(&frame).await.is_err() {
                return false;
            }
        }
        true
    }
}

/// The current signed epoch fact as one control-only frame, when the subkey chains at the
/// current epoch. Signed fresh for the send so its issued-at is the send instant.
fn current_epoch_frame(role: &ControlRole) -> Option<String> {
    let now = crate::http::now_ms().max(0) as u64;
    role.epoch_frame(now)
}

/// Every registered node in the workspace except the hub itself, sorted for a stable order.
fn peer_ids(role: &ControlRole) -> Vec<String> {
    let workspace = role.workspace_id();
    let mut peers: Vec<String> = role
        .devices
        .lock()
        .map(|devices| {
            devices
                .list_for(&workspace)
                .into_iter()
                .map(|device| device.id)
                .collect()
        })
        .unwrap_or_default();
    peers.retain(|peer| peer != role.hub_node_id());
    peers.sort();
    peers.dedup();
    peers
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::net::SocketAddr;
    use std::path::Path;
    use std::time::Duration;

    use ed25519_dalek::{SigningKey, VerifyingKey};
    use summrise_control::devices::Device;
    use summrise_mesh::relay::RelayServer;
    use summrise_mesh::Broker;

    use crate::capabilities::terminal;
    use crate::config::{Config, RoleConfig};
    use crate::hub::DeviceControlAudit;
    use crate::mcp::DeviceServer;
    use crate::mesh::{DialSlot, MeshError, MeshLink};
    use crate::node::WorkspacePin;
    use crate::test_support::TempDir;
    use summrise_mesh::Identity;

    const ROOT_SEED: [u8; 32] = [0x61; 32];
    const SUBKEY_SEED: [u8; 32] = [0x62; 32];
    const SUBKEY2_SEED: [u8; 32] = [0x63; 32];
    const HUB_SEED: [u8; 32] = [0x64; 32];
    const NODE_SEED: [u8; 32] = [0x65; 32];
    /// How long a test waits for a broadcast to land.
    const PATIENCE: Duration = Duration::from_secs(20);

    fn root() -> SigningKey {
        SigningKey::from_bytes(&ROOT_SEED)
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// A valid (unused) device public key in hex: the removal target in the bump tests.
    fn dummy_device_id() -> String {
        hex(&SigningKey::from_bytes(&[0x66; 32])
            .verifying_key()
            .to_bytes())
    }

    fn write_private(path: &Path, text: &str) {
        fs::write(path, text).expect("the fixture file is written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).expect("chmod 0600");
        }
    }

    /// A real broker and relay on ephemeral loopback ports, serving for the test's lifetime.
    async fn broker_and_relay() -> (String, SocketAddr) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback broker listener");
        let address = listener.local_addr().expect("the broker address");
        tokio::spawn(async move {
            axum::serve(listener, Broker::new().router())
                .await
                .expect("the test broker serves");
        });
        let relay_bind: SocketAddr = "127.0.0.1:0".parse().expect("a loopback relay address");
        let server = RelayServer::bind(relay_bind, Duration::from_secs(5))
            .await
            .expect("a relay");
        let relay = server.local_addr();
        tokio::spawn(async move { server.run().await });
        (format!("http://{address}"), relay)
    }

    /// A hub data dir with an epoch-1 subkey at the configured custody paths and a pulled-up
    /// mesh broker/relay.
    fn make_hub_config(
        dir: &TempDir,
        broker: &str,
        relay: SocketAddr,
        now: u64,
    ) -> (Config, Identity) {
        let data = dir.join("hub");
        fs::create_dir_all(data.join("control")).expect("the hub control dir");
        write_private(&data.join("identity.key"), &format!("{}\n", hex(&HUB_SEED)));
        write_private(
            &data.join("control/subkey.seed"),
            &format!("{}\n", hex(&SUBKEY_SEED)),
        );
        let certificate = summrise_protocol::sign_subkey(
            &root(),
            1,
            &SigningKey::from_bytes(&SUBKEY_SEED).verifying_key(),
            now - 1_000,
        );
        write_private(
            &data.join("control/subkey.cert.json"),
            &serde_json::to_string(&certificate.to_value()).expect("cert json"),
        );
        let mut config = crate::entry::test_support::config(&data);
        config.mesh_broker = Some(broker.to_owned());
        config.mesh_relay = Some(relay.to_string());
        config.role.control.min_epoch = 1;
        let identity = crate::identity::load_or_mint(&data).expect("the hub identity");
        (config, identity)
    }

    /// A node data dir (node role, own identity) pointed at the same broker/relay.
    fn make_node_config(dir: &TempDir, broker: &str, relay: SocketAddr) -> (Config, Identity) {
        let data = dir.join("node");
        fs::create_dir_all(&data).expect("the node data dir");
        write_private(
            &data.join("identity.key"),
            &format!("{}\n", hex(&NODE_SEED)),
        );
        let mut config = crate::entry::test_support::config(&data);
        config.role = RoleConfig::default();
        config.mesh_broker = Some(broker.to_owned());
        config.mesh_relay = Some(relay.to_string());
        let identity = crate::identity::load_or_mint(&data).expect("the node identity");
        (config, identity)
    }

    /// The hub's serving session, with its `DialHandle` published into the slot exactly as
    /// `mesh::spawn` does. The returned task runs `mesh::serve` on the session's serve half.
    async fn spawn_hub_serving(
        config: &Config,
        root_key: VerifyingKey,
    ) -> (DialSlot, tokio::task::JoinHandle<Result<(), MeshError>>) {
        let mut link = MeshLink::from_config(config)
            .expect("the hub mesh facts build a link")
            .expect("the hub names a broker");
        link.set_punch_timeout_for_test(300);
        let session = link.join().await.expect("the hub joins the mesh");
        let half = session.serve_half();
        let handle = summrise_mesh::DialHandle::new(session);
        let slot = DialSlot::new();
        slot.publish(1, handle);
        let server = DeviceServer::new(config, terminal::Limits::default());
        let peer = link.peer_id();
        let serving = tokio::spawn(crate::mesh::serve(half, server, root_key, peer, false));
        (slot, serving)
    }

    /// The node's serving session over the shipped mesh serve; the session is kept alive by the
    /// caller for the test's lifetime.
    async fn start_node_serving(
        config: &Config,
        root_key: VerifyingKey,
    ) -> (
        summrise_mesh::MeshSession,
        tokio::task::JoinHandle<Result<(), MeshError>>,
    ) {
        let mut link = MeshLink::from_config(config)
            .expect("the node mesh facts build a link")
            .expect("the node names a broker");
        link.set_punch_timeout_for_test(300);
        let session = link.join().await.expect("the node joins the mesh");
        let half = session.serve_half();
        let server = DeviceServer::new(config, terminal::Limits::default());
        let peer = link.peer_id();
        let serving = tokio::spawn(crate::mesh::serve(half, server, root_key, peer, false));
        (session, serving)
    }

    /// Register one device row in the hub's control store (the broadcast's peer list).
    fn register_node(role: &ControlRole, id: &str, now: u64) {
        let workspace = role.workspace_id();
        role.devices
            .lock()
            .expect("devices lock")
            .register_for(
                Device {
                    id: id.to_owned(),
                    public_key: id.to_owned(),
                    name: Some("node".to_owned()),
                    registered_at_ms: now,
                    last_seen_ms: now,
                    last_version: None,
                    owner: workspace,
                },
                &workspace,
            )
            .expect("the node row registers");
    }

    /// Pre-stage the N+1 subkey seed and root-signed certificate at the hub's configured paths.
    fn stage_next_subkey(role: &ControlRole, seed: [u8; 32], epoch: u64, now: u64) {
        let key = SigningKey::from_bytes(&seed);
        write_private(&role.config.subkey.key_file, &format!("{}\n", hex(&seed)));
        let certificate =
            summrise_protocol::sign_subkey(&root(), epoch, &key.verifying_key(), now - 1_000);
        write_private(
            &role.config.subkey.certificate_file,
            &serde_json::to_string(&certificate.to_value()).expect("cert json"),
        );
    }

    /// Wait for the node's pin to satisfy `ready`, within [`PATIENCE`].
    async fn wait_pin(ready: impl Fn(&WorkspacePin) -> bool) -> WorkspacePin {
        let deadline = tokio::time::Instant::now() + PATIENCE;
        loop {
            if let Some(pin) = crate::node::current_pin() {
                if ready(&pin) {
                    return pin;
                }
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the node pin reaches the expected state in time"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn pin_file(data: &Path) -> serde_json::Value {
        let text =
            fs::read_to_string(data.join("workspace-pin.json")).expect("the pin file is written");
        serde_json::from_str(&text).expect("the pin file is JSON")
    }

    fn node_audit_is_clean(data: &Path) -> bool {
        let text = fs::read_to_string(data.join("events.jsonl")).unwrap_or_default();
        text.trim().is_empty()
    }

    /// The hub's boot fact reaches the node on the mesh, confirms the enrollment pin and is
    /// persisted with `confirmed_at_ms` — and, D3, the admitted control fact writes no refusal
    /// audit row.
    #[tokio::test(flavor = "current_thread")]
    async fn the_hub_boot_fact_confirms_the_node_pin_and_persists_it_without_a_refusal_row() {
        let _floor = crate::node::process_floor_for_test(0);
        let now = crate::http::now_ms().max(0) as u64;
        let (broker, relay) = broker_and_relay().await;
        let hub_dir = TempDir::new("broadcast-boot-hub");
        let node_dir = TempDir::new("broadcast-boot-node");
        let (hub_config, _hub_identity) = make_hub_config(&hub_dir, &broker, relay, now);
        let (node_config, node_identity) = make_node_config(&node_dir, &broker, relay);
        let _pin_store = crate::node::pin_store_for_test(&node_config.data, node_identity.clone());
        let root_key = root().verifying_key();

        let (slot, _hub_serving) = spawn_hub_serving(&hub_config, root_key).await;
        let runtime =
            crate::hub::open_with_root(&hub_config, root_key, now).expect("the hub opens");
        assert_eq!(
            runtime.fact_sink.published(),
            1,
            "the hub boot published the current epoch fact"
        );
        assert_eq!(runtime.fact_sink.kinds(), vec![ControlFactKind::Epoch]);
        register_node(&runtime.control, &node_identity.public_hex(), now);
        let _broadcast = attach(Arc::clone(&runtime.control), &runtime.fact_sink, slot);

        // The node was enrolled at epoch 1: its pin exists but is unconfirmed until a signed
        // fact confirms it.
        let workspace = runtime.control.workspace_id().as_hex();
        crate::node::seed_pin(WorkspacePin::from_credential(&workspace, 1));
        let (_session, _serving) = start_node_serving(&node_config, root_key).await;

        let pin = wait_pin(|pin| pin.grant_epoch() == 1 && pin.is_confirmed()).await;
        assert_eq!(pin.workspace(), workspace);
        let persisted = pin_file(&node_config.data);
        assert_eq!(persisted["workspace"], workspace.as_str());
        assert_eq!(persisted["grant_epoch"], 1);
        assert!(
            persisted["confirmed_at_ms"].is_u64(),
            "the signed fact persisted the confirmation: {persisted}"
        );
        assert!(
            node_audit_is_clean(&node_config.data),
            "D3: an admitted control fact writes no refusal audit row"
        );
    }

    /// A hub bump (the removal path publishes the revocation and epoch facts) is broadcast to
    /// the online node: the epoch fact raises and confirms the pin, persists it, and the
    /// revocation fact (not a mesh control-only frame) is never sent to produce a refusal row.
    #[tokio::test(flavor = "current_thread")]
    async fn a_bump_broadcast_raises_the_node_pin_and_writes_no_refusal_row() {
        let _floor = crate::node::process_floor_for_test(0);
        let now = crate::http::now_ms().max(0) as u64;
        let (broker, relay) = broker_and_relay().await;
        let hub_dir = TempDir::new("broadcast-bump-hub");
        let node_dir = TempDir::new("broadcast-bump-node");
        let (hub_config, _hub_identity) = make_hub_config(&hub_dir, &broker, relay, now);
        let (node_config, node_identity) = make_node_config(&node_dir, &broker, relay);
        let _pin_store = crate::node::pin_store_for_test(&node_config.data, node_identity.clone());
        let root_key = root().verifying_key();

        let (slot, _hub_serving) = spawn_hub_serving(&hub_config, root_key).await;
        let runtime =
            crate::hub::open_with_root(&hub_config, root_key, now).expect("the hub opens");
        register_node(&runtime.control, &node_identity.public_hex(), now);
        let _broadcast = attach(Arc::clone(&runtime.control), &runtime.fact_sink, slot);
        let workspace = runtime.control.workspace_id().as_hex();
        crate::node::seed_pin(WorkspacePin::from_credential(&workspace, 1));
        let (_session, _serving) = start_node_serving(&node_config, root_key).await;
        wait_pin(|pin| pin.grant_epoch() == 1 && pin.is_confirmed()).await;

        // The operator pre-stages the epoch-2 subkey, then the removal bumps and reloads it.
        stage_next_subkey(&runtime.control, SUBKEY2_SEED, 2, now);
        let dummy = dummy_device_id();
        register_node(&runtime.control, &dummy, now);
        let audit = DeviceControlAudit::new(&hub_config.data);
        let outcome = runtime
            .control
            .remove_device(&dummy, now, &audit)
            .await
            .expect("the removal bumps the epoch");
        assert_eq!(outcome.epoch, 2);
        assert!(outcome.subkey_reloaded, "the epoch-2 subkey is installed");
        let kinds = runtime.fact_sink.kinds();
        assert_eq!(
            kinds,
            vec![
                ControlFactKind::Epoch,
                ControlFactKind::Revocations,
                ControlFactKind::Epoch
            ],
            "the removal published the revocation fact then the epoch fact: {kinds:?}"
        );

        let pin = wait_pin(|pin| pin.grant_epoch() == 2 && pin.is_confirmed()).await;
        assert_eq!(pin.workspace(), workspace);
        let persisted = pin_file(&node_config.data);
        assert_eq!(persisted["grant_epoch"], 2);
        assert!(
            persisted["confirmed_at_ms"].is_u64(),
            "the epoch-2 fact persisted the confirmation: {persisted}"
        );
        assert_eq!(
            crate::node::process_min_epoch(),
            2,
            "the raised pin installed floor 2 for the node"
        );
        assert!(
            node_audit_is_clean(&node_config.data),
            "D3: the epoch fact confirms with no refusal row and the revocation fact is not \
             sent as a mesh call frame"
        );
    }

    /// A node that was offline during the bump receives the current epoch fact on reconnect
    /// (the retry/heartbeat path), raises its floor from 1 to 2 and persists it.
    #[tokio::test(flavor = "current_thread")]
    async fn a_reconnect_receives_the_current_fact_and_raises_the_floor() {
        let _floor = crate::node::process_floor_for_test(0);
        let now = crate::http::now_ms().max(0) as u64;
        let (broker, relay) = broker_and_relay().await;
        let hub_dir = TempDir::new("broadcast-reconnect-hub");
        let node_dir = TempDir::new("broadcast-reconnect-node");
        let (hub_config, _hub_identity) = make_hub_config(&hub_dir, &broker, relay, now);
        let (node_config, node_identity) = make_node_config(&node_dir, &broker, relay);
        let _pin_store = crate::node::pin_store_for_test(&node_config.data, node_identity.clone());
        let root_key = root().verifying_key();

        // The node is registered but has not joined yet: the hub's boot fact has no peer to
        // reach, so the broadcast worker keeps retrying.
        let (slot, _hub_serving) = spawn_hub_serving(&hub_config, root_key).await;
        let runtime =
            crate::hub::open_with_root(&hub_config, root_key, now).expect("the hub opens");
        register_node(&runtime.control, &node_identity.public_hex(), now);
        let _broadcast = attach(Arc::clone(&runtime.control), &runtime.fact_sink, slot);
        let workspace = runtime.control.workspace_id().as_hex();

        // The bump happens while the node is away: epoch 2 is now the hub's current fact.
        stage_next_subkey(&runtime.control, SUBKEY2_SEED, 2, now);
        let dummy = dummy_device_id();
        register_node(&runtime.control, &dummy, now);
        let audit = DeviceControlAudit::new(&hub_config.data);
        let outcome = runtime
            .control
            .remove_device(&dummy, now, &audit)
            .await
            .expect("the removal bumps the epoch");
        assert_eq!(outcome.epoch, 2);

        // The node comes back with its pre-bump pin (epoch 1, unconfirmed): the next retry
        // delivers the current epoch-2 fact, which raises and confirms it.
        crate::node::seed_pin(WorkspacePin::from_credential(&workspace, 1));
        let (_session, _serving) = start_node_serving(&node_config, root_key).await;
        let pin = wait_pin(|pin| pin.grant_epoch() == 2 && pin.is_confirmed()).await;
        assert_eq!(pin.workspace(), workspace);
        assert_eq!(crate::node::process_min_epoch(), 2);
        let persisted = pin_file(&node_config.data);
        assert_eq!(persisted["grant_epoch"], 2);
        assert!(persisted["confirmed_at_ms"].is_u64(), "{persisted}");
        assert!(
            node_audit_is_clean(&node_config.data),
            "the reconnect fact is admitted as control with no refusal row"
        );
    }
}
