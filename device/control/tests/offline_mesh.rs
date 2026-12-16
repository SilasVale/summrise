//! The offline workspace mesh record seam (`--set-workspace-mesh`): lock, hub binding,
//! the mesh crate's broker/pin policy, atomic persist plus one `workspace.mesh` audit row,
//! clear/idempotence, and reload through a real control role.

mod common;

use common::*;
use ed25519_dalek::SigningKey;
use summrise_control::audit::Audit;
use summrise_control::hex;
use summrise_control::offline::{clear_mesh_offline, set_mesh_offline, OfflineMeshError};
use summrise_control::role::{ControlRole, OpenMode};
use summrise_control::store::workspace::store::persist;
use summrise_control::workspace::{Member, PrincipalId, Role, Workspace};

const BROKER: &str = "https://100.85.163.159:8443";

fn pin(byte: u8) -> String {
    // A pin must name a real Ed25519 point; derive a deterministic one from a fixed seed.
    hex::encode(
        &SigningKey::from_bytes(&[byte; 32])
            .verifying_key()
            .to_bytes(),
    )
}

fn hub_id_for(seed: [u8; 32]) -> String {
    hex::encode(&SigningKey::from_bytes(&seed).verifying_key().to_bytes())
}

fn only_mesh_rows(rows: &[serde_json::Value]) -> Vec<&serde_json::Value> {
    rows.iter()
        .filter(|row| row.get("kind").and_then(|value| value.as_str()) == Some("workspace.mesh"))
        .collect()
}

#[tokio::test]
async fn an_offline_mesh_set_persists_validates_reloads_and_writes_one_audit_row() {
    let fixture = Fixture::new("offline-mesh", None).await;
    let Fixture {
        dir,
        cfg,
        workspace_id,
        hub_id,
        role,
        state,
        root,
        ..
    } = fixture;
    let audit = Audit::new(dir.path(), 1 << 20);
    let pin = pin(0xd1);

    // A running hub holds control.lock: the offline write refuses without touching the store.
    let running = set_mesh_offline(
        &cfg.control_dir,
        &hub_id,
        BROKER,
        std::slice::from_ref(&pin),
        &audit,
        NOW,
    )
    .await
    .expect_err("a running hub refuses the offline mesh write");
    assert_eq!(running.code(), "hub_store_locked");
    assert!(audit.is_empty(), "a refused write records no audit row");
    assert!(
        Workspace::load_strict(&cfg.control_dir)
            .expect("workspace loads")
            .expect("workspace exists")
            .mesh
            .is_none(),
        "a refused write leaves no mesh record"
    );
    drop(state);
    drop(role);

    let outcome = set_mesh_offline(
        &cfg.control_dir,
        &hub_id,
        &format!("{BROKER}/"),
        std::slice::from_ref(&pin),
        &audit,
        NOW + 1_000,
    )
    .await
    .expect("the stopped store accepts a valid mesh record");
    assert_eq!(outcome.workspace, workspace_id.as_hex());
    assert_eq!(outcome.hub, hub_id);
    assert_eq!(outcome.broker, BROKER, "the origin is canonicalized");
    assert_eq!(outcome.pins, vec![pin.clone()]);

    let stored = Workspace::load_strict(&cfg.control_dir)
        .expect("workspace loads")
        .expect("workspace exists");
    let mesh = stored.mesh.as_ref().expect("the mesh record is persisted");
    assert_eq!(mesh.broker, BROKER);
    assert_eq!(mesh.pins_hex(), vec![pin.clone()]);
    assert_eq!(
        stored.grant_epoch, 1,
        "the mesh write never moves the epoch"
    );
    assert_eq!(
        stored.hub.as_deref(),
        Some(hub_id.as_str()),
        "the hub binding is untouched"
    );

    // One `workspace.mesh` audit row, naming the actor, workspace, broker and pin count only.
    let rows = audit.newest(10).await;
    let mesh_rows = only_mesh_rows(&rows);
    assert_eq!(mesh_rows.len(), 1, "one audit row for the set: {rows:?}");
    let expected_detail = format!(
        "workspace_mesh set; workspace={}; broker={BROKER}; pins=1",
        workspace_id.as_hex()
    );
    assert_eq!(
        mesh_rows[0].get("detail").and_then(|value| value.as_str()),
        Some(expected_detail.as_str())
    );
    assert_eq!(
        mesh_rows[0].get("actor").and_then(|value| value.as_str()),
        Some("session"),
        "the actor is the offline workspace admin label"
    );
    assert!(
        !mesh_rows[0].to_string().contains(&pin),
        "the audit row records the pin count, not a pin value"
    );

    // The next real hub open loads the persisted record (file round-trip + reload).
    let reopened = ControlRole::open(
        &cfg.control_dir,
        &cfg,
        &hub_id,
        &root.verifying_key(),
        OpenMode::Open,
        NOW + 2_000,
    )
    .expect("the hub opens over the updated store");
    let reloaded = reopened
        .workspace()
        .mesh
        .expect("the opened role sees the mesh record");
    assert_eq!(reloaded.broker, BROKER);
    assert_eq!(reloaded.pins_hex(), vec![pin]);
}

#[tokio::test]
async fn an_offline_mesh_set_accepts_a_two_pin_rotation_and_refuses_invalid_records_untouched() {
    let fixture = Fixture::new("offline-mesh-invalid", None).await;
    let Fixture {
        dir,
        cfg,
        hub_id,
        role,
        state,
        ..
    } = fixture;
    let audit = Audit::new(dir.path(), 1 << 20);
    drop(state);
    drop(role);

    // Invalid broker grammars and pin/policy violations each return their closed wire code.
    let cases: Vec<(&str, Vec<String>, &str)> = vec![
        ("not a broker", vec![pin(0xd2)], "invalid_mesh_broker"),
        (
            "https://100.85.163.159:8443/with-path",
            vec![pin(0xd2)],
            "invalid_mesh_broker",
        ),
        (
            "http://100.85.163.159:8443",
            vec![pin(0xd2)],
            "invalid_mesh_broker",
        ),
        (
            "http://127.0.0.1:8080",
            vec![pin(0xd2)],
            "invalid_mesh_broker",
        ),
        (BROKER, vec!["zz".to_owned()], "invalid_mesh_pin"),
        (BROKER, vec![pin(0xd2), pin(0xd2)], "invalid_mesh_pin"),
        (
            BROKER,
            vec![pin(0xd2), pin(0xd3), pin(0xd4)],
            "too_many_mesh_pins",
        ),
    ];
    for (broker, pins, expected) in cases {
        let error = set_mesh_offline(&cfg.control_dir, &hub_id, broker, &pins, &audit, NOW)
            .await
            .expect_err("an invalid mesh record refuses");
        assert_eq!(error.code(), expected, "broker={broker} pins={pins:?}");
        assert!(
            matches!(error, OfflineMeshError::Invalid(code) if code == expected),
            "the policy refusal is the mesh crate's closed code"
        );
    }
    let stored = Workspace::load_strict(&cfg.control_dir)
        .expect("workspace loads")
        .expect("workspace exists");
    assert!(stored.mesh.is_none(), "no refused record was persisted");
    assert!(
        audit.is_empty(),
        "no refused record wrote an audit row: {:?}",
        audit.newest(10).await
    );

    // Two distinct pins are the rotation record; a second set replaces the first record and
    // appends its own row.
    let first = pin(0xd5);
    let next = pin(0xd6);
    let outcome = set_mesh_offline(
        &cfg.control_dir,
        &hub_id,
        BROKER,
        &[first.clone(), next.clone()],
        &audit,
        NOW + 10,
    )
    .await
    .expect("two pins are accepted");
    assert_eq!(outcome.pins, vec![first.clone(), next.clone()]);
    let stored = Workspace::load_strict(&cfg.control_dir)
        .expect("workspace loads")
        .expect("workspace exists");
    assert_eq!(
        stored.mesh.expect("record").pins_hex(),
        vec![first, next.clone()]
    );
    let rows = audit.newest(10).await;
    let mesh_rows = only_mesh_rows(&rows);
    assert_eq!(mesh_rows.len(), 1);
    assert!(mesh_rows[0]
        .get("detail")
        .and_then(|value| value.as_str())
        .is_some_and(|detail| detail.ends_with("pins=2")));

    // A later one-pin set replaces the rotation record in place (one more row).
    let settled = pin(0xd7);
    set_mesh_offline(
        &cfg.control_dir,
        &hub_id,
        BROKER,
        std::slice::from_ref(&settled),
        &audit,
        NOW + 20,
    )
    .await
    .expect("the record can be narrowed back to one pin");
    let stored = Workspace::load_strict(&cfg.control_dir)
        .expect("workspace loads")
        .expect("workspace exists");
    assert_eq!(stored.mesh.expect("record").pins_hex(), vec![settled]);
    assert_eq!(only_mesh_rows(&audit.newest(10).await).len(), 2);
}

#[tokio::test]
async fn an_offline_mesh_clear_removes_the_record_writes_one_row_and_is_idempotent() {
    let fixture = Fixture::new("offline-mesh-clear", None).await;
    let Fixture {
        dir,
        cfg,
        workspace_id,
        hub_id,
        role,
        state,
        ..
    } = fixture;
    let audit = Audit::new(dir.path(), 1 << 20);
    drop(state);
    drop(role);

    // Clearing an already-clear record succeeds idempotently: no write, no row.
    let empty = clear_mesh_offline(&cfg.control_dir, &hub_id, &audit, NOW)
        .await
        .expect("clearing an absent record is idempotent");
    assert_eq!(empty.workspace, workspace_id.as_hex());
    assert_eq!(empty.hub, hub_id);
    assert!(!empty.cleared);
    assert_eq!(empty.broker, None);
    assert!(empty.pins.is_empty());
    assert!(audit.is_empty());
    let before = std::fs::read(cfg.control_dir.join("workspace.json")).expect("workspace file");

    let pin = pin(0xd8);
    set_mesh_offline(
        &cfg.control_dir,
        &hub_id,
        BROKER,
        std::slice::from_ref(&pin),
        &audit,
        NOW + 10,
    )
    .await
    .expect("the record is set");

    let cleared = clear_mesh_offline(&cfg.control_dir, &hub_id, &audit, NOW + 20)
        .await
        .expect("the record is cleared");
    assert!(cleared.cleared);
    assert_eq!(cleared.workspace, workspace_id.as_hex());
    assert_eq!(cleared.hub, hub_id);
    assert_eq!(cleared.broker.as_deref(), Some(BROKER));
    assert_eq!(cleared.pins, vec![pin]);
    let stored = Workspace::load_strict(&cfg.control_dir)
        .expect("workspace loads")
        .expect("workspace exists");
    assert!(stored.mesh.is_none(), "the clear persists the absence");
    let rows = audit.newest(10).await;
    let mesh_rows = only_mesh_rows(&rows);
    assert_eq!(mesh_rows.len(), 2, "set + clear rows: {rows:?}");
    assert_eq!(
        mesh_rows[0]
            .get("detail")
            .and_then(|value| value.as_str())
            .map(|detail| detail.contains("workspace_mesh cleared;")),
        Some(true),
        "the clear row names the removed broker/pin count: {:?}",
        mesh_rows[0]
    );

    // A second clear changes no file and writes no new row.
    let after_first_clear =
        std::fs::read(cfg.control_dir.join("workspace.json")).expect("workspace file");
    let again = clear_mesh_offline(&cfg.control_dir, &hub_id, &audit, NOW + 30)
        .await
        .expect("a second clear is idempotent");
    assert!(!again.cleared);
    assert_eq!(
        std::fs::read(cfg.control_dir.join("workspace.json")).expect("workspace file"),
        after_first_clear
    );
    assert_eq!(only_mesh_rows(&audit.newest(10).await).len(), 2);
    assert_eq!(
        before, after_first_clear,
        "the clear restores the pre-set workspace bytes exactly"
    );
}

#[tokio::test]
async fn an_offline_mesh_write_requires_a_canonical_hub_bound_store_and_ignores_member_roles() {
    let fixture = Fixture::new("offline-mesh-binding", None).await;
    let Fixture {
        dir,
        cfg,
        hub_id,
        role,
        state,
        ..
    } = fixture;
    let audit = Audit::new(dir.path(), 1 << 20);
    let pin = pin(0xd9);

    // Another hub node id: the binding is not this hub's (checked once the lock is free).
    drop(state);
    drop(role);
    let other_hub = hub_id_for([0x55; 32]);
    let mismatch = set_mesh_offline(
        &cfg.control_dir,
        &other_hub,
        BROKER,
        std::slice::from_ref(&pin),
        &audit,
        NOW,
    )
    .await
    .expect_err("a foreign hub node id refuses");
    assert_eq!(mismatch.code(), "hub_mismatch");
    assert!(matches!(
        mismatch,
        OfflineMeshError::HubMismatch { recorded, own } if recorded == hub_id && own == other_hub
    ));
    assert!(Workspace::load_strict(&cfg.control_dir)
        .expect("workspace loads")
        .expect("workspace exists")
        .mesh
        .is_none());

    // A non-canonical hub node id is refused as a store refusal before touching the file.
    let bad_id = set_mesh_offline(
        &cfg.control_dir,
        "not-a-key",
        BROKER,
        std::slice::from_ref(&pin),
        &audit,
        NOW,
    )
    .await
    .expect_err("a non-canonical hub id refuses");
    assert_eq!(bad_id.code(), "hub_store_invalid");

    // Its own isolated store: unbound, absent, and a member-only workspace.
    let isolated = TempDir::new("offline-mesh-unbound");
    let control = isolated.path().join("control");
    std::fs::create_dir_all(&control).expect("control dir");
    let hub_id = hub_id_for([0x56; 32]);

    let absent = set_mesh_offline(
        &control,
        &hub_id,
        BROKER,
        std::slice::from_ref(&pin),
        &audit,
        NOW,
    )
    .await
    .expect_err("a store with no workspace refuses");
    assert_eq!(absent.code(), "hub_store_invalid");

    persist(&control.join("workspace.json"), &Workspace::fresh()).expect("persist");
    let unbound = set_mesh_offline(
        &control,
        &hub_id,
        BROKER,
        std::slice::from_ref(&pin),
        &audit,
        NOW,
    )
    .await
    .expect_err("an unbound workspace refuses");
    assert_eq!(unbound.code(), "hub_unbound");
    assert!(
        audit.is_empty(),
        "no binding refusal wrote an audit row: {:?}",
        audit.newest(10).await
    );

    // The offline actor is the workspace's own admin principal: a workspace whose only member
    // is a non-admin is still administrable by the offline custody path.
    let mut member_only = Workspace::fresh();
    member_only.hub = Some(hub_id.clone());
    member_only.members = vec![Member {
        principal: PrincipalId::mint(),
        role: Role::Member,
        joined_at_ms: 0,
        label: Some("member".to_owned()),
    }];
    member_only.principals = 1;
    persist(&control.join("workspace.json"), &member_only).expect("persist member-only");
    let outcome = set_mesh_offline(
        &control,
        &hub_id,
        BROKER,
        std::slice::from_ref(&pin),
        &audit,
        NOW + 1,
    )
    .await
    .expect("the offline admin path does not depend on member roles");
    assert_eq!(outcome.workspace, member_only.id.as_hex());
    assert_eq!(
        Workspace::load_strict(&control)
            .expect("workspace loads")
            .expect("workspace exists")
            .mesh
            .expect("record")
            .pins_hex(),
        vec![pin]
    );
}
