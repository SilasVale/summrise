//! M5 epoch-rotation drill over real `summrise-device` processes.
//!
//! One hub and one or two nodes as real binaries, the hub's custody built by the real M4a
//! ceremony CLI and the nodes enrolled through the hub entry's real `POST /devices` bootstrap.
//! The fixture lives in [`common::drill`]; the O23 fixture's helpers and build pin are reused
//! from [`common`] (the binary must be built with
//! `SUMMRISE_CONSOLE_GRANT_KEY=48075a597e721a156e2e0799de5cc0c5324dc6e7eaf1cdd46250868ec53215dd`).
//!
//! What these tests prove that the M4a in-process P7 tests cannot:
//!
//! - the **offline ceremony bump** (`--control-bump-epoch` on a stopped hub) followed by a real
//!   hub restart, with two real nodes learning epoch N+1 only from the P7 broadcast fact;
//! - both nodes persist `workspace-pin.json` (`grant_epoch`, `confirmed_at_ms`), keep the floor
//!   across a node restart, and write **no D3 refusal audit row** for the admitted fact;
//! - revocation facts are **not** carried over P7 (no `peer-revocations.json` on either node);
//! - token evidence with real HTTP: a pre-bump epoch-N token is refused `401` with the hub's
//!   `denied` row detail `stale_epoch`, a legacy token (`grant_epoch` absent) stays valid, and a
//!   fresh epoch-(N+1) token minted after the bump works;
//! - rollback guard: restoring epoch N before a node confirms N+1 works; after confirmation the
//!   node's persisted floor refuses the downgrade fact and its pin is never lowered or rewritten;
//! - pin-write failure degrades `/api/health` and `/api/status` to 503 `pin: pin_io`, so the drill
//!   verdict fails; recovery restores readiness and persists the learned floor;
//! - forged control facts are refused and audited (`(unknown)` / `bad_grant`), while a
//!   foreign-workspace fact verifies as control and confirms nothing with no audit row.

#![cfg(unix)]

mod common;

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use ed25519_dalek::{Signer, SigningKey};
use serde_json::{json, Value};

use common::drill::{
    hub_denied_rows, refusal_rows, run_device, Drill, DRILL_PATIENCE, NODE_A_SEED,
};
use common::*;

const FOREIGN_WORKSPACE: &str = "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";

fn node_b(drill: &Drill) -> &common::drill::NodeSlot {
    &drill.nodes[1]
}

fn node_a_id() -> String {
    public_hex(&NODE_A_SEED)
}

fn workspace_epoch(drill: &Drill) -> u64 {
    let text = fs::read_to_string(drill.hub_data.join("control/workspace.json"))
        .expect("workspace.json is readable");
    let value: Value = serde_json::from_str(&text).expect("workspace.json is JSON");
    value["grant_epoch"].as_u64().expect("a workspace epoch")
}

fn pin_bytes(drill: &Drill, index: usize) -> Vec<u8> {
    fs::read(drill.nodes[index].data.join("workspace-pin.json")).expect("the pin file is readable")
}

fn denial_begins(events: &[Value]) -> Vec<Value> {
    events
        .iter()
        .filter(|row| row["event"] == "begin" && row["decision"] == "deny")
        .cloned()
        .collect()
}

fn failed_ends(events: &[Value]) -> Vec<Value> {
    events
        .iter()
        .filter(|row| row["event"] == "end" && row["ok"] == json!(false))
        .cloned()
        .collect()
}

fn write_fixture_file(path: &Path, text: &str) {
    fs::write(path, text).expect("the fixture file is written");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).expect("0600 fixture file");
    }
}

/// The drill verdict: hub healthy and every node healthy with a confirmed pin at the current
/// hub epoch. A degraded `/api/health` must make this false — a degraded node never passes.
async fn drill_passes(drill: &Drill) -> bool {
    if drill.hub_health().await.status() != 200 {
        return false;
    }
    for index in 0..drill.nodes.len() {
        if drill.node_health(index).await.status() != 200 {
            return false;
        }
        match drill.pin_json(index) {
            Some(pin)
                if pin["grant_epoch"] == json!(drill.hub_epoch)
                    && pin["confirmed_at_ms"].is_u64() => {}
            _ => return false,
        }
    }
    true
}

/// Wait until node `index` has at least `want` deny-begin rows (a refused fact writes the
/// refusal pair); return all of its events.
async fn wait_denials(drill: &Drill, index: usize, want: usize) -> Vec<Value> {
    let deadline = Instant::now() + DRILL_PATIENCE;
    loop {
        let events = drill.node_events(index);
        if denial_begins(&events).len() >= want {
            return events;
        }
        if Instant::now() >= deadline {
            panic!(
                "node {} wrote no refusal row for the downgrade fact; events: {events:?}",
                drill.nodes[index].label
            );
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

/// Wait until the hub audit index has a `denied` row with `detail` (e.g. `stale_epoch`).
async fn wait_hub_denied(drill: &Drill, detail: &str) -> Vec<Value> {
    let deadline = Instant::now() + DRILL_PATIENCE;
    loop {
        let rows = hub_denied_rows(&drill.hub_audit_rows());
        if rows.iter().any(|row| row["detail"] == detail) {
            return rows;
        }
        if Instant::now() >= deadline {
            panic!(
                "no hub denied row with detail {detail}; audit rows: {:?}",
                drill.hub_audit_rows()
            );
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

/// A signed `ControlStateV1` fact as JSON: the control member of a control-only frame.
fn signed_control_fact(
    workspace: &str,
    epoch: u64,
    issued_at_ms: u64,
    signer: &SigningKey,
) -> Value {
    let mut fact =
        summrise_protocol::ControlStateV1::new(workspace, epoch, issued_at_ms, &"00".repeat(64))
            .expect("a valid control fact");
    fact.signature = hex(&signer.sign(fact.canonical_message().as_bytes()).to_bytes());
    serde_json::to_value(&fact).expect("the fact serializes")
}

// ---------------------------------------------------------------------------------------------
// 1. The rotation: two real nodes learn N+1 from the P7 broadcast, persist the pin/floor, write
//    no D3 refusal row, and the token evidence distinguishes stale epoch-bound, legacy and fresh.
// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_drill_rotates_two_nodes_over_p7_refuses_stale_tokens_and_keeps_d3_clean() {
    let mut drill = Drill::setup(2).await;
    drill.bring_up_epoch_one().await;

    // Baseline: hub health facts and both nodes pinned/confirmed at epoch 1 by the P7 boot fact.
    let health = drill.hub_health().await;
    assert_eq!(health.status(), 200);
    let hub_health = health.json();
    assert_eq!(hub_health["status"], "ok", "{hub_health}");
    assert_eq!(hub_health["entry"], true, "{hub_health}");
    assert_eq!(hub_health["role"], "hub", "{hub_health}");
    assert_eq!(hub_health["scope"], "hub", "{hub_health}");
    for index in 0..2 {
        let pin = drill
            .pin_json(index)
            .expect("the boot fact persisted a pin");
        assert_eq!(pin["workspace"], json!(drill.workspace_hex));
        assert_eq!(pin["grant_epoch"], 1, "{pin}");
        assert!(
            pin["confirmed_at_ms"].is_u64(),
            "the boot fact confirmed: {pin}"
        );
        assert_eq!(drill.node_health(index).await.status(), 200);
        assert!(
            refusal_rows(&drill.node_events(index)).is_empty(),
            "D3 baseline: an admitted boot fact writes no refusal row: {:?}",
            drill.node_events(index)
        );
        assert!(
            !drill.nodes[index]
                .data
                .join("peer-revocations.json")
                .exists(),
            "no revocation was carried to the node"
        );
    }
    let node_b_credential_before =
        fs::read_to_string(node_b(&drill).data.join("console-token.json"))
            .expect("the enrollment credential is readable");

    // A running hub holds the control lock: the offline bump refuses with its closed code and
    // changes nothing.
    let busy = drill.run_bump(1);
    assert_eq!(
        busy.status.code(),
        Some(2),
        "a running hub refuses the bump"
    );
    let busy_err = String::from_utf8_lossy(&busy.stderr);
    assert!(
        busy_err.starts_with("summrise-device: hub_store_locked: "),
        "running hub refusal: {busy_err}"
    );
    assert_eq!(
        workspace_epoch(&drill),
        1,
        "the locked refusal changed nothing"
    );

    // Mint the pre-bump tokens while the hub is stopped: one epoch-1-bound token (the only token
    // that can later prove `stale_epoch`) and one legacy token (`grant_epoch` absent).
    drill.stop_hub();
    let node_a = node_a_id();
    let pre_bump_token = drill.mint_token(1, "pre-bump-epoch-1", &node_a, Some(1));
    let legacy_token = drill.mint_token(1, "legacy-no-epoch", &node_a, None);
    drill.start_hub().await;

    // Baseline at epoch 1: both tokens work against the real entry and node A.
    let baseline_pre = drill.mcp_call_ok(&pre_bump_token, &node_a, 1).await;
    assert_eq!(baseline_pre.status(), 200, "{}", baseline_pre.text());
    assert_state_ok(&baseline_pre);
    let baseline_legacy = drill.mcp_call_ok(&legacy_token, &node_a, 2).await;
    assert_eq!(baseline_legacy.status(), 200, "{}", baseline_legacy.text());
    assert_state_ok(&baseline_legacy);
    assert!(
        hub_denied_rows(&drill.hub_audit_rows()).is_empty(),
        "no token denial at epoch 1"
    );

    // Prepare the rotation on the stopped hub. Negative controls first: a wrong expected epoch
    // and a foreign root anchor both refuse by closed code and change no state.
    drill.stop_hub();
    let _backup_one = drill.backup("epoch-1");
    drill.set_role_epoch(2);
    let wrong_expect = drill.run_bump(9);
    assert_eq!(wrong_expect.status.code(), Some(2));
    let err = String::from_utf8_lossy(&wrong_expect.stderr);
    assert!(
        err.starts_with("summrise-device: expect_epoch_mismatch: "),
        "{err}"
    );
    assert_eq!(workspace_epoch(&drill), 1);
    let foreign_root_file = drill.dir.join("foreign-root.pub");
    let foreign_signing = SigningKey::from_bytes(&[0x7c; 32]);
    write_fixture_file(
        &foreign_root_file,
        &format!("{}\n", hex(foreign_signing.verifying_key().as_bytes())),
    );
    let foreign_anchor = run_device(&[
        "--control-bump-epoch",
        "--data",
        drill.hub_data.to_str().expect("utf8"),
        "--expect-epoch",
        "1",
        "--root-public-key-file",
        foreign_root_file.to_str().expect("utf8"),
    ]);
    assert_eq!(foreign_anchor.status.code(), Some(2));
    let err = String::from_utf8_lossy(&foreign_anchor.stderr);
    assert!(
        err.starts_with("summrise-device: root_anchor_mismatch: "),
        "foreign anchor refusal: {err}"
    );
    assert!(
        err.contains("does not match the build's pinned workspace root key"),
        "foreign anchor detail: {err}"
    );
    assert_eq!(workspace_epoch(&drill), 1, "refusals changed nothing");

    // An identical root anchor with a certificate that does not chain at the target epoch is
    // refused by the subkey chain check, again without a write.
    let cert_two_path = drill.hub_data.join("secrets/epoch-2.cert.json");
    let good_cert_two = fs::read(&cert_two_path).expect("the epoch-2 cert is readable");
    fs::copy(
        drill.hub_data.join("secrets/epoch-1.cert.json"),
        &cert_two_path,
    )
    .expect("stage the wrong-epoch certificate");
    let bad_chain = drill.run_bump(1);
    assert_eq!(bad_chain.status.code(), Some(2));
    let err = String::from_utf8_lossy(&bad_chain.stderr);
    assert!(
        err.starts_with("summrise-device: subkey_chain_invalid: "),
        "wrong-epoch certificate refusal: {err}"
    );
    fs::write(&cert_two_path, &good_cert_two).expect("restore the epoch-2 certificate");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&cert_two_path, fs::Permissions::from_mode(0o600))
            .expect("the restored certificate is 0600");
    }
    assert_eq!(workspace_epoch(&drill), 1, "refusals changed nothing");

    // The real offline bump: 1 -> 2, one `workspace.epoch` audit row in the hub's events.
    drill.bump_to(2);
    let epoch_rows: Vec<Value> = drill
        .hub_events()
        .into_iter()
        .filter(|row| row["kind"] == "workspace.epoch")
        .collect();
    assert_eq!(epoch_rows.len(), 1, "one epoch audit row: {epoch_rows:?}");
    assert_eq!(
        epoch_rows[0]["detail"], "grant_epoch 1 -> 2",
        "{}",
        epoch_rows[0]
    );

    // Mint a fresh epoch-2-bound token *after* the bump (the same `grant_epoch: Some(epoch)` the
    // control handler writes), and keep the epoch-2 backup for the restore step below.
    let fresh_token = drill.mint_token(2, "fresh-epoch-2", &node_a, Some(2));
    let _backup_two = drill.backup("epoch-2");

    // Restart the hub (restart, not a hot reload): both nodes are online and learn epoch 2 only
    // from the P7 control-state fact their hub broadcasts.
    drill.start_hub().await;
    let pin_a = drill.wait_pin(0, 2).await;
    let pin_b = drill.wait_pin(1, 2).await;
    for (index, pin) in [(0, &pin_a), (1, &pin_b)] {
        assert_eq!(pin["workspace"], json!(drill.workspace_hex), "{pin}");
        assert_eq!(pin["grant_epoch"], 2, "{pin}");
        assert!(
            pin["confirmed_at_ms"].is_u64(),
            "confirmed_at_ms persisted: {pin}"
        );
        let health = drill.node_health(index).await;
        assert_eq!(health.status(), 200, "{}", health.text());
        let events = drill.node_events(index);
        assert!(
            refusal_rows(&events).is_empty(),
            "D3: the admitted epoch-2 fact wrote no refusal audit row on {}: {events:?}",
            drill.nodes[index].label
        );
        assert!(
            !drill.nodes[index]
                .data
                .join("peer-revocations.json")
                .exists(),
            "no revocation fact travels over P7"
        );
    }
    assert_eq!(
        fs::read_to_string(node_b(&drill).data.join("console-token.json"))
            .expect("the enrollment credential is readable"),
        node_b_credential_before,
        "the node learned epoch 2 from the control fact, not from a new credential"
    );
    // A node restart keeps the persisted floor: the pin file is unchanged and the node stays at
    // epoch 2 (the hub's equal-epoch heartbeat re-confirms nothing and writes no row).
    let pin_a_before_restart = pin_bytes(&drill, 0);
    drill.stop_node(0);
    drill.start_node(0).await;
    let pin_a_after = drill.wait_pin(0, 2).await;
    assert_eq!(pin_a_after["grant_epoch"], 2, "{pin_a_after}");
    assert_eq!(
        pin_bytes(&drill, 0),
        pin_a_before_restart,
        "a restart does not rewrite the confirmed epoch-2 pin"
    );
    assert_eq!(drill.node_health(0).await.status(), 200);
    assert!(
        refusal_rows(&drill.node_events(0)).is_empty(),
        "an equal-epoch re-confirmation writes no refusal row"
    );

    // Token evidence. The epoch-1-bound token minted before the bump is now stale: 401 with the
    // bearer challenge and a hub `denied` audit row whose detail is `stale_epoch`.
    let stale = drill.mcp_call(&pre_bump_token, &node_a, 3).await;
    assert_eq!(stale.status(), 401, "stale epoch token: {}", stale.text());
    assert!(
        stale
            .header("www-authenticate")
            .unwrap_or_default()
            .contains("invalid_token"),
        "stale token challenge: {:?}",
        stale.header("www-authenticate")
    );
    let stale_body = stale.json();
    assert_eq!(stale_body["error"], "unauthorized", "{stale_body}");
    assert!(
        stale_body["message"]
            .as_str()
            .is_some_and(|message| message.contains("stale")),
        "stale token message: {stale_body}"
    );
    let denied = wait_hub_denied(&drill, "stale_epoch").await;
    assert_eq!(
        denied
            .iter()
            .filter(|row| row["detail"] == "stale_epoch")
            .count(),
        1,
        "exactly one stale_epoch denial: {denied:?}"
    );
    assert_eq!(denied[0]["status"], 401, "{}", denied[0]);

    // A legacy token (no `grant_epoch` in the record) stays valid across the bump.
    let legacy = drill.mcp_call_ok(&legacy_token, &node_a, 4).await;
    assert_eq!(legacy.status(), 200, "{}", legacy.text());
    assert_state_ok(&legacy);

    // The fresh epoch-2 token minted after the bump works and reaches the node.
    let fresh = drill.mcp_call_ok(&fresh_token, &node_a, 5).await;
    assert_eq!(fresh.status(), 200, "{}", fresh.text());
    assert_state_ok(&fresh);

    // Only the epoch-1 token was denied at the hub; the legacy and fresh calls wrote no denial.
    let hub_audit = drill.hub_audit_rows();
    assert_eq!(
        hub_denied_rows(&hub_audit).len(),
        1,
        "one denied row only: {:?}",
        hub_denied_rows(&hub_audit)
    );
    assert_eq!(drill.node_health(1).await.status(), 200);
    assert!(
        drill_passes(&drill).await,
        "the rotation drill verdict passes"
    );
}

// ---------------------------------------------------------------------------------------------
// 2. Rollback guard: restoring epoch N before a node confirms N+1 is allowed and works; after a
//    node confirmed N+1 the restored epoch-N hub cannot downgrade it, and its pin is untouched.
// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rollback_before_confirmation_restores_epoch_n_and_after_confirmation_refuses_downgrade() {
    let mut drill = Drill::setup(2).await;
    drill.bring_up_epoch_one().await;
    let node_a = node_a_id();

    // Baseline token at epoch 1 so "N works after rollback" is a real call.
    drill.stop_hub();
    let epoch_one_token = drill.mint_token(1, "epoch-1", &node_a, Some(1));
    drill.start_hub().await;
    let baseline = drill.mcp_call_ok(&epoch_one_token, &node_a, 1).await;
    assert_state_ok(&baseline);

    // (a) Rollback before any node confirms N+1: take the epoch-1 backup, stop both nodes,
    // bump the hub to 2 (no node hears it), then restore the epoch-1 state.
    drill.stop_hub();
    let backup_one = drill.backup("epoch-1");
    drill.stop_node(0);
    drill.stop_node(1);
    drill.bump_to(2);
    assert_eq!(workspace_epoch(&drill), 2);
    drill.start_hub().await;
    assert_eq!(
        drill.hub_health().await.status(),
        200,
        "the hub opens at epoch 2 while the nodes are offline"
    );
    // Give the broadcaster a beat: both nodes are offline, so neither can confirm.
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(drill.pin_json(0).expect("pin")["grant_epoch"], 1);
    assert_eq!(drill.pin_json(1).expect("pin")["grant_epoch"], 1);
    drill.stop_hub();

    drill.restore(&backup_one);
    drill.hub_epoch = 1;
    assert_eq!(workspace_epoch(&drill), 1);
    drill.start_hub().await;
    assert_eq!(
        drill.hub_health().await.status(),
        200,
        "the restored epoch-1 hub opens"
    );

    // Both nodes come back at epoch 1; the restored hub serves N and the epoch-1 token works.
    drill.start_node(0).await;
    drill.start_node(1).await;
    let pin_a = drill.wait_pin(0, 1).await;
    let pin_b = drill.wait_pin(1, 1).await;
    assert_eq!(pin_a["grant_epoch"], 1, "{pin_a}");
    assert_eq!(pin_b["grant_epoch"], 1, "{pin_b}");
    let rolled_back = drill.mcp_call_ok(&epoch_one_token, &node_a, 2).await;
    assert_eq!(rolled_back.status(), 200, "{}", rolled_back.text());
    assert_state_ok(&rolled_back);
    for index in 0..2 {
        assert!(
            refusal_rows(&drill.node_events(index)).is_empty(),
            "no node saw the epoch-2 fact it never received: {:?}",
            drill.node_events(index)
        );
    }

    // (b) Now the real rotation: both online nodes confirm epoch 2 from the P7 broadcast.
    drill.stop_hub();
    drill.bump_to(2);
    let _backup_two = drill.backup("epoch-2");
    drill.start_hub().await;
    let pin_a_two = drill.wait_pin(0, 2).await;
    let pin_b_two = drill.wait_pin(1, 2).await;
    assert_eq!(pin_a_two["grant_epoch"], 2);
    assert_eq!(pin_b_two["grant_epoch"], 2);
    for index in 0..2 {
        assert!(
            refusal_rows(&drill.node_events(index)).is_empty(),
            "the epoch-2 fact was admitted cleanly"
        );
    }
    let pin_a_confirmed = pin_bytes(&drill, 0);
    let pin_b_confirmed = pin_bytes(&drill, 1);

    // Attempt the downgrade: stop the hub, restore the epoch-1 state, start it.
    drill.stop_hub();
    drill.restore(&backup_one);
    drill.hub_epoch = 1;
    drill.start_hub().await;
    assert_eq!(
        drill.hub_health().await.status(),
        200,
        "the old epoch-1 hub opens"
    );
    assert_eq!(workspace_epoch(&drill), 1);

    // Each node's persisted floor refuses the epoch-1 fact: the refusal is audited (this is a
    // denied control fact, not an admitted one), the pin is unchanged and never lowered.
    for index in 0..2 {
        let events = wait_denials(&drill, index, 1).await;
        let begins = denial_begins(&events);
        assert!(
            begins.iter().all(|row| row["tool"] == "(unknown)"),
            "a refused control fact is named (unknown): {begins:?}"
        );
        let ends = failed_ends(&events);
        assert!(
            ends.iter().any(|row| row["error_kind"] == "bad_grant"),
            "the below-floor fact is refused bad_grant: {ends:?}"
        );
        let pin = drill.pin_json(index).expect("the pin survives");
        assert_eq!(pin["workspace"], json!(drill.workspace_hex), "{pin}");
        assert_eq!(pin["grant_epoch"], 2, "no downgrade: {pin}");
        assert!(pin["confirmed_at_ms"].is_u64(), "{pin}");
        assert_eq!(drill.node_health(index).await.status(), 200);
    }
    assert_eq!(
        pin_bytes(&drill, 0),
        pin_a_confirmed,
        "the node pin file is never rewritten by a refused downgrade"
    );
    assert_eq!(
        pin_bytes(&drill, 1),
        pin_b_confirmed,
        "the node pin file is never rewritten by a refused downgrade"
    );
    assert!(
        !drill_passes(&drill).await,
        "a rolled-back hub is not the drill state"
    );

    // Fix forward: restore the epoch-2 state and start the hub again. The nodes stay at floor 2.
    drill.stop_hub();
    drill.restore(&_backup_two);
    drill.hub_epoch = 2;
    drill.start_hub().await;
    assert_eq!(drill.hub_health().await.status(), 200);
    assert_eq!(workspace_epoch(&drill), 2);
    let refusals_after_restore = [
        refusal_rows(&drill.node_events(0)).len(),
        refusal_rows(&drill.node_events(1)).len(),
    ];
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(
        refusal_rows(&drill.node_events(0)).len(),
        refusals_after_restore[0],
        "the restored epoch-2 fact is admitted and adds no refusal row"
    );
    assert_eq!(
        refusal_rows(&drill.node_events(1)).len(),
        refusals_after_restore[1],
        "the restored epoch-2 fact is admitted and adds no refusal row"
    );
    assert_eq!(pin_bytes(&drill, 0), pin_a_confirmed);
    assert_eq!(pin_bytes(&drill, 1), pin_b_confirmed);
    assert!(
        drill_passes(&drill).await,
        "restoring N+1 recovers the drill with both nodes at floor 2"
    );
}

// ---------------------------------------------------------------------------------------------
// 3. Pin write failure: readiness degrades to 503 with the closed `pin: pin_io` code, the drill
//    verdict fails, and recovery persists the learned floor.
// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pin_write_failure_degrades_readiness_and_never_passes_the_drill() {
    let mut drill = Drill::setup(2).await;
    drill.bring_up_epoch_one().await;

    // Rotate on the stopped hub, then obstruct node B's pin-write temporary sibling before the
    // hub restarts: node A confirms normally while node B's write fails with `pin_io`.
    drill.stop_hub();
    drill.bump_to(2);
    let obstruction = node_b(&drill).data.join("workspace-pin.json.tmp");
    fs::create_dir_all(&obstruction).expect("the obstructing directory is created");
    drill.start_hub().await;

    // Node A proves the healthy half of the same rotation.
    let pin_a = drill.wait_pin(0, 2).await;
    assert_eq!(pin_a["grant_epoch"], 2, "{pin_a}");
    assert_eq!(drill.node_health(0).await.status(), 200);
    assert!(refusal_rows(&drill.node_events(0)).is_empty());

    // Node B: in-memory floor moved (the fact was admitted) but the pin could not be persisted,
    // so both readiness probes answer 503 with the closed `pin: pin_io` reason.
    let degraded = drill.wait_node_health(1, &[503], Some("pin: pin_io")).await;
    assert_eq!(degraded.status(), 503);
    let body = degraded.json();
    assert_eq!(body["status"], "degraded", "{body}");
    assert_eq!(body["reason"], "pin: pin_io", "{body}");
    let status_probe = drill.node_status(1).await;
    assert_eq!(status_probe.status(), 503, "{}", status_probe.text());
    assert_eq!(
        status_probe.json()["reason"],
        "pin: pin_io",
        "{}",
        status_probe.text()
    );
    let pin_b = drill.pin_json(1).expect("the old pin file is still there");
    assert_eq!(
        pin_b["grant_epoch"], 1,
        "the failed write left the old pin: {pin_b}"
    );
    let stderr = fs::read_to_string(node_b(&drill).logs.join("node-b.err")).unwrap_or_default();
    assert!(
        stderr.contains("the workspace pin was not persisted: pin_io"),
        "node B names the failed write: {stderr}"
    );
    assert!(
        refusal_rows(&drill.node_events(1)).is_empty(),
        "the admitted fact is still not a refusal; the readiness probe is the guard"
    );
    assert!(
        !drill_passes(&drill).await,
        "a degraded node never passes the drill verdict"
    );

    // Recovery: fix the storage, set the deployment floor to the learned epoch before restarting
    // (never delete or inject the pin file), then the node confirms and persists epoch 2.
    fs::remove_dir_all(&obstruction).expect("the obstruction is removed");
    assert!(!obstruction.exists());
    drill.nodes[1].floor_env = Some(2);
    drill.stop_node(1);
    drill.start_node(1).await;
    let recovered = drill.wait_pin(1, 2).await;
    assert_eq!(recovered["workspace"], json!(drill.workspace_hex));
    assert_eq!(recovered["grant_epoch"], 2, "{recovered}");
    assert!(recovered["confirmed_at_ms"].is_u64(), "{recovered}");
    assert_eq!(drill.node_health(1).await.status(), 200);
    assert!(
        refusal_rows(&drill.node_events(1)).is_empty(),
        "the recovery fact is admitted with no refusal row"
    );
    assert!(
        drill_passes(&drill).await,
        "the drill passes only after readiness and the persisted floor recover"
    );
}

// ---------------------------------------------------------------------------------------------
// 4. Control-fact authenticity: a forged fact is refused and audited; a fact owned by another
//    workspace verifies as control and confirms nothing.
// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_forged_control_fact_is_refused_and_audited_and_a_foreign_fact_confirms_nothing() {
    let mut drill = Drill::setup(1).await;
    drill.bring_up_epoch_one().await;
    drill.stop_hub();
    drill.bump_to(2);
    drill.start_hub().await;
    let node_id = node_a_id();
    let pin = drill.wait_pin(0, 2).await;
    assert_eq!(pin["grant_epoch"], 2);
    assert!(refusal_rows(&drill.node_events(0)).is_empty());

    // A throwaway mesh peer dials the node directly (the same inbound path the hub's broadcaster
    // uses) and sends two control-only frames in order: first a validly signed fact for another
    // workspace, then a forged fact for this workspace.
    let probe_id = public_hex(&[0x7b; 32]);
    let (_probe_session, mut channel) = drill.open_probe(&node_id).await;
    let now = now_ms();
    let epoch_two_subkey = drill.subkey_seed(2);
    let epoch_two_cert = drill.subkey_cert(2);
    let foreign = json!({
        "id": 0,
        "control": signed_control_fact(FOREIGN_WORKSPACE, 2, now, &epoch_two_subkey),
        "subkey": epoch_two_cert,
    });
    let foreign_answer =
        Drill::send_frame(&mut channel, 1, foreign, Duration::from_millis(1_200)).await;
    assert!(
        foreign_answer.is_none(),
        "a verified foreign-workspace control fact is admitted as control and answered with \
         nothing: {foreign_answer:?}"
    );

    let forged_signer = SigningKey::from_bytes(&[0x7d; 32]);
    let forged = json!({
        "id": 0,
        "control": signed_control_fact(&drill.workspace_hex, 2, now, &forged_signer),
    });
    let forged_answer = Drill::send_frame(&mut channel, 2, forged, Duration::from_secs(10))
        .await
        .expect("a forged control fact is refused with an answer");
    assert!(
        forged_answer.get("error").is_some(),
        "the forged fact answers a refusal: {forged_answer}"
    );

    // Exactly one refusal pair exists — the foreign fact wrote no row. Both frames reached the
    // node over the probe channel (the forge answer proves the earlier frame was processed first).
    let events = drill.node_events(0);
    let begins = denial_begins(&events);
    assert_eq!(
        begins.len(),
        1,
        "only the forged fact is audited: {events:?}"
    );
    assert_eq!(begins[0]["tool"], "(unknown)", "{}", begins[0]);
    assert_eq!(begins[0]["peer"], json!(probe_id), "{}", begins[0]);
    let ends = failed_ends(&events);
    assert_eq!(ends.len(), 1, "one refusal end row: {events:?}");
    assert_eq!(ends[0]["error_kind"], "bad_grant", "{}", ends[0]);

    // Neither frame moved the pin or the workspace: the forged fact was refused, and the foreign
    // workspace's verified fact confirmed nothing.
    let after = drill.pin_json(0).expect("the pin file is still present");
    assert_eq!(after["workspace"], json!(drill.workspace_hex), "{after}");
    assert_eq!(after["grant_epoch"], 2, "{after}");
    assert_eq!(after["confirmed_at_ms"], pin["confirmed_at_ms"], "{after}");
    assert_eq!(drill.node_health(0).await.status(), 200);
    assert!(
        !drill.nodes[0].data.join("peer-revocations.json").exists(),
        "no revocation state was written by the probe"
    );
}
