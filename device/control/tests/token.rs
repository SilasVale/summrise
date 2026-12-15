//! The token seam (`summrise_control::token`): bearer authentication, door selection, scope and
//! aggregate resolution, grant-bearer verification, child grant + route preparation, and the
//! best-effort last-used / audit-denial records S4's MCP doors call.

mod common;

use std::collections::BTreeSet;

use common::*;
use ed25519_dalek::Signer as _;
use serde_json::{json, Value};
use summrise_control::audit::Caller;
use summrise_control::config::ControlConfig;
use summrise_control::grants::{Grant, GrantEnvelope};
use summrise_control::serve::PresenceFacts;
use summrise_control::token::{
    authenticate_token, online_target, opens_aggregate, opens_device, prepare, record_denied,
    record_used, resolve, resolve_wire_device, scoped_devices, verify_grant_bearer, DeviceRef,
    DoorRefusal, GrantBearerRefusal, PrepareRefusal, Resolution, TokenAuthRefusal, TokenFacts,
    WireRefusal,
};
use summrise_control::tokens::{Draft, TokenKind, TokenScope};
use summrise_control::workspace::{Principal, PrincipalId, Role, WorkspaceId, WorkspacePolicy};
use summrise_protocol::principal::Role as ClaimRole;
use summrise_protocol::route::RouteGrantEnvelope;
use summrise_protocol::SubkeyCertificate;

fn tenant(tag: &str) -> Fixture {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    rt.block_on(Fixture::new(tag, Some("http://broker.invalid:8080")))
}

fn facts_for(fixture: &Fixture, device: &str) -> TokenFacts {
    let (meta, secret) = device_token(fixture, device, &["files.read"], Some(1));
    authenticate_token(&fixture.state, &secret, NOW)
        .unwrap_or_else(|error| panic!("token {meta:?} refused: {error:?}"))
}

#[test]
fn authenticate_token_reports_the_record_and_refuses_unknown_foreign_and_stale() {
    let fixture = tenant("tok-auth");
    let (meta, secret) = fixture.create_token(
        "fleet",
        TokenScope::Devices(vec![fixture.device_a.clone(), fixture.device_b.clone()]),
        &["files.read", "terminal.create"],
        Some(1),
        Some(Role::Admin),
        Some(3600),
    );
    let facts = authenticate_token(&fixture.state, &secret, NOW).expect("live token authenticates");
    assert_eq!(facts.id, meta.id);
    assert_eq!(facts.name, "fleet");
    assert_eq!(facts.kind, TokenKind::Fleet);
    assert_eq!(facts.device_id, "");
    assert_eq!(
        facts.device_ids,
        Some(vec![fixture.device_a.clone(), fixture.device_b.clone()])
    );
    assert_eq!(facts.tools, vec!["files.read", "terminal.create"]);
    assert!(!facts.allow_destructive);
    assert_eq!(facts.workspace_hex, fixture.workspace_id.as_hex());
    assert_eq!(facts.grant_epoch, Some(1));
    assert_eq!(facts.expires_at_ms, Some(NOW + 3600 * 1000));
    assert_eq!(facts.role, Some(Role::Admin));
    assert_eq!(facts.door(), "/mcp/all");
    assert_eq!(facts.role_or_operator(), Role::Admin);

    // A secret that matches no token in this workspace is Unknown.
    let wrong = format!("srm_{}", "00".repeat(32));
    assert_eq!(
        authenticate_token(&fixture.state, &wrong, NOW),
        Err(TokenAuthRefusal::Unknown)
    );

    // Another workspace's token is Unknown here (the hash is only looked up in this workspace).
    let other = WorkspaceId::mint();
    let (_, foreign_secret) = fixture
        .role
        .tokens
        .lock()
        .unwrap()
        .create_for(
            Draft {
                name: "foreign".into(),
                scope: TokenScope::Device(fixture.device_a.clone()),
                tools: vec!["files.read".into()],
                advertised_tools: BTreeSet::new(),
                allow_destructive: false,
                expires_in_s: None,
                grant_epoch: None,
                role: None,
            },
            |_| true,
            NOW,
            &other,
        )
        .expect("foreign token creates");
    assert_eq!(
        authenticate_token(&fixture.state, &foreign_secret, NOW),
        Err(TokenAuthRefusal::Unknown)
    );
}

#[test]
fn authenticate_token_refuses_expired_then_stale_then_member_in_console_order() {
    let fixture = tenant("tok-order");
    // Expired: refused as Expired even when it also carries a member role.
    let (_, expired) = fixture.create_token(
        "expired-member",
        TokenScope::Device(fixture.device_a.clone()),
        &["files.read"],
        Some(1),
        Some(Role::Member),
        Some(3_600),
    );
    assert_eq!(
        authenticate_token(&fixture.state, &expired, NOW + 3_600_000),
        Err(TokenAuthRefusal::Expired)
    );
    // Expired beats rung: the same row before expiry is Member, below.
    assert_eq!(
        authenticate_token(&fixture.state, &expired, NOW + 3_599_999),
        Err(TokenAuthRefusal::Member)
    );

    // Stale epoch: refused as StaleEpoch even when it also carries a member role.
    let (_, stale) = fixture.create_token(
        "stale-member",
        TokenScope::Device(fixture.device_a.clone()),
        &["files.read"],
        Some(0),
        Some(Role::Member),
        None,
    );
    assert_eq!(
        authenticate_token(&fixture.state, &stale, NOW),
        Err(TokenAuthRefusal::StaleEpoch)
    );

    // Member: a live epoch-bearing member token is refused as Member.
    let (_, member) = fixture.create_token(
        "member",
        TokenScope::Device(fixture.device_a.clone()),
        &["files.read"],
        Some(1),
        Some(Role::Member),
        None,
    );
    assert_eq!(
        authenticate_token(&fixture.state, &member, NOW),
        Err(TokenAuthRefusal::Member)
    );

    // The legacy shapes are admitted: no epoch claim, no role claim.
    let (_, legacy) = fixture.create_token(
        "legacy",
        TokenScope::Device(fixture.device_a.clone()),
        &["files.read"],
        None,
        None,
        None,
    );
    let facts = authenticate_token(&fixture.state, &legacy, NOW).expect("legacy arrives");
    assert_eq!(facts.grant_epoch, None);
    assert_eq!(facts.role, None);
    assert_eq!(facts.role_or_operator(), Role::Operator);
    assert_eq!(facts.door(), format!("/mcp/{}", short(&fixture.device_a)));
}

fn short(device_id: &str) -> String {
    format!("{}…", &device_id[..12])
}

#[test]
fn doors_follow_the_token_kind_and_never_confirm_another_device() {
    let fixture = tenant("tok-doors");
    let fleet = facts_for_fleet(&fixture);
    assert_eq!(opens_aggregate(&fleet), Ok(()));
    assert_eq!(
        opens_device(&fleet, &fixture.device_a),
        Err(DoorRefusal::WrongDoor {
            door: "/mcp/all".into()
        })
    );
    assert_eq!(fleet.door(), "/mcp/all");

    let device = facts_for(&fixture, &fixture.device_a);
    assert_eq!(opens_device(&device, &fixture.device_a), Ok(()));
    assert_eq!(
        opens_aggregate(&device),
        Err(DoorRefusal::WrongDoor {
            door: format!("/mcp/{}", short(&fixture.device_a))
        })
    );
    // A device token for A at B's door is a foreign-device refusal naming A's door, never B's.
    assert_eq!(
        opens_device(&device, &fixture.device_b),
        Err(DoorRefusal::ForeignDevice {
            door: format!("/mcp/{}", short(&fixture.device_a))
        })
    );
    assert_eq!(
        DoorRefusal::WrongDoor {
            door: "/mcp/all".into()
        }
        .code(),
        "api_token_wrong_endpoint"
    );
    assert_eq!(
        DoorRefusal::ForeignDevice {
            door: "/mcp/abc".into()
        }
        .code(),
        "api_token_device_mismatch"
    );
    // The doors name the token by its own door, never by the id the caller asked for.
    let refusal = opens_device(&device, &fixture.device_b).unwrap_err();
    assert_eq!(refusal.door(), format!("/mcp/{}", short(&fixture.device_a)));
}

fn facts_for_fleet(fixture: &Fixture) -> TokenFacts {
    let (_, secret) = fixture.create_token(
        "fleet",
        TokenScope::Devices(vec![fixture.device_a.clone(), fixture.device_b.clone()]),
        &["files.read"],
        Some(1),
        Some(Role::Operator),
        None,
    );
    authenticate_token(&fixture.state, &secret, NOW).expect("fleet token authenticates")
}

#[test]
fn scoped_devices_keep_token_order_and_a_removed_id_is_inert() {
    let fixture = tenant("tok-scope");
    fixture.seed_device(&fixture.device_a, Some("alpha"));
    fixture.seed_device(&fixture.device_b, Some("beta"));
    fixture.seed_device(&fixture.device_c, Some("gamma"));
    let removed = hex::encode(&[0x88u8; 32]);
    let (_, secret) = fixture.create_token(
        "fleet",
        TokenScope::Devices(vec![
            fixture.device_c.clone(),
            removed.clone(),
            fixture.device_a.clone(),
            fixture.device_b.clone(),
        ]),
        &["files.read"],
        Some(1),
        Some(Role::Admin),
        None,
    );
    let facts = authenticate_token(&fixture.state, &secret, NOW).unwrap();
    let scoped = scoped_devices(&fixture.state, &facts, NOW);
    let ids: Vec<&str> = scoped.iter().map(|d| d.wire_id.as_str()).collect();
    // Token order, not registry order; an id that is no longer registered is skipped.
    assert_eq!(
        ids,
        vec![
            fixture.device_c.as_str(),
            fixture.device_a.as_str(),
            fixture.device_b.as_str()
        ]
    );
    assert_eq!(scoped[1].name.as_deref(), Some("alpha"));
    assert_eq!(scoped[1].peer_id, fixture.device_a);
}

#[test]
fn online_target_comes_only_from_the_presence_seam_in_scope_order() {
    let fixture = tenant("tok-online");
    fixture.seed_device(&fixture.device_a, None);
    fixture.seed_device(&fixture.device_b, None);
    let (_, secret) = fixture.create_token(
        "fleet",
        TokenScope::Devices(vec![fixture.device_a.clone(), fixture.device_b.clone()]),
        &["files.read"],
        Some(1),
        None,
        None,
    );
    let facts = authenticate_token(&fixture.state, &secret, NOW).unwrap();
    // No presence source: no online target, never a guessed first device.
    assert_eq!(online_target(&fixture.state, &facts, NOW), None);

    fixture.presence.set(
        &fixture.device_a,
        PresenceFacts {
            online: true,
            ..Default::default()
        },
    );
    assert_eq!(
        online_target(&fixture.state, &facts, NOW).map(|d| d.wire_id),
        Some(fixture.device_a.clone())
    );

    fixture.presence.set(
        &fixture.device_b,
        PresenceFacts {
            online: true,
            ..Default::default()
        },
    );
    // Scope order wins: A is listed first and is online.
    assert_eq!(
        online_target(&fixture.state, &facts, NOW).map(|d| d.wire_id),
        Some(fixture.device_a.clone())
    );
}

#[test]
fn resolve_precedence_id_name_service_uri_scope_and_unknowns() {
    let fixture = tenant("tok-resolve");
    fixture.seed_device(&fixture.device_a, Some("alpha"));
    fixture.seed_device(&fixture.device_b, Some("beta"));
    fixture.seed_device(&fixture.device_c, Some("gamma"));
    let (_, secret) = fixture.create_token(
        "fleet",
        TokenScope::Devices(vec![
            fixture.device_a.clone(),
            fixture.device_b.clone(),
            fixture.device_c.clone(),
        ]),
        &["files.read"],
        Some(1),
        None,
        None,
    );
    let facts = authenticate_token(&fixture.state, &secret, NOW).unwrap();
    // Directory: A and B offer files.read; C offers notes.read.
    fixture
        .state
        .register_services(&fixture.device_a, &service_names(&["files.read"]))
        .unwrap();
    fixture
        .state
        .register_services(&fixture.device_b, &service_names(&["files.read"]))
        .unwrap();
    fixture
        .state
        .register_services(&fixture.device_c, &service_names(&["notes.read"]))
        .unwrap();

    let id = resolve(&fixture.state, &facts, &fixture.device_a, NOW);
    assert_eq!(
        id.device().map(|d| d.wire_id.as_str()),
        Some(fixture.device_a.as_str())
    );

    let name = resolve(&fixture.state, &facts, "beta", NOW);
    assert_eq!(
        name.device().map(|d| d.wire_id.as_str()),
        Some(fixture.device_b.as_str())
    );

    // A service with two holders inside the token's scope is AmbiguousService, bounded to the
    // token's order.
    match resolve(&fixture.state, &facts, "files.read", NOW) {
        Resolution::AmbiguousService(devices) => {
            let ids: Vec<&str> = devices.iter().map(|d| d.wire_id.as_str()).collect();
            assert_eq!(
                ids,
                vec![fixture.device_a.as_str(), fixture.device_b.as_str()]
            );
        }
        other => panic!("expected AmbiguousService, got {other:?}"),
    }
    // A URI addresses only the service namespace: bare name and mcp:// both resolve.
    for request in ["mcp://notes.read", "notes.read"] {
        let resolved = resolve(&fixture.state, &facts, request, NOW);
        assert_eq!(
            resolved.device().map(|d| d.wire_id.as_str()),
            Some(fixture.device_c.as_str()),
            "{request}"
        );
    }
    // A URI naming no offered service is Unknown; a bare string naming no device/service too.
    for request in ["mcp://nothing.read", "nobody", "not a service!"] {
        assert_eq!(
            resolve(&fixture.state, &facts, request, NOW),
            Resolution::Unknown,
            "{request}"
        );
    }
    // A registered device outside the token's scope is OutOfScope: the fleet knows it exists.
    let (_, hub_only) = fixture.create_token(
        "hub-only",
        TokenScope::Devices(vec![fixture.hub_id.clone()]),
        &["files.read"],
        Some(1),
        None,
        None,
    );
    let hub_facts = authenticate_token(&fixture.state, &hub_only, NOW).unwrap();
    assert_eq!(
        resolve(&fixture.state, &hub_facts, &fixture.device_a, NOW),
        Resolution::OutOfScope
    );
    // A service whose holders are all outside the scope is Unknown (no oracle).
    assert_eq!(
        resolve(&fixture.state, &hub_facts, "notes.read", NOW),
        Resolution::Unknown
    );
}

#[test]
fn resolve_applies_revocation_then_workspace_policy() {
    let fixture = tenant("tok-policy");
    fixture.seed_device(&fixture.device_a, None);
    fixture.seed_device(&fixture.device_b, None);
    let facts = facts_for(&fixture, &fixture.device_a);

    // Open workspace: a same-workspace device resolves.
    assert_eq!(
        resolve(&fixture.state, &facts, &fixture.device_a, NOW)
            .device()
            .map(|d| d.wire_id.clone()),
        Some(fixture.device_a.clone())
    );

    // Strict workspace without a grant: PolicyDenied. Grant it via the admin route, and it
    // resolves again.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let router = summrise_control::serve::router(fixture.state.clone());
        let answer = send(
            &router,
            axum::http::Method::POST,
            "/workspace/policy",
            Some(json!({ "policy": "strict" })),
            Some(fixture.admin()),
            &[],
        )
        .await;
        assert_eq!(
            answer.status,
            axum::http::StatusCode::OK,
            "{:?}",
            answer.body
        );

        assert_eq!(
            resolve(&fixture.state, &facts, &fixture.device_a, NOW),
            Resolution::PolicyDenied {
                workspace_mismatch: false
            }
        );
        let grant = send(
            &router,
            axum::http::Method::POST,
            "/workspace/grants",
            Some(json!({ "device_id": fixture.device_a })),
            Some(fixture.admin()),
            &[],
        )
        .await;
        assert_eq!(grant.status, axum::http::StatusCode::OK, "{:?}", grant.body);
        assert_eq!(
            resolve(&fixture.state, &facts, &fixture.device_a, NOW)
                .device()
                .map(|d| d.wire_id.as_str()),
            Some(fixture.device_a.as_str())
        );
    });

    // Revocation outranks policy: a revoked device is Revoked, never resolved.
    fixture
        .role
        .revoke_peer(&fixture.device_b, 1, NOW + 1)
        .expect("revocation records");
    let facts_b = facts_for(&fixture, &fixture.device_b);
    assert_eq!(
        resolve(&fixture.state, &facts_b, &fixture.device_b, NOW + 2),
        Resolution::Revoked
    );
}

#[test]
fn resolve_wire_device_checks_registry_and_profile() {
    let fixture = tenant("tok-wire");
    let workspace = fixture.workspace_id;
    assert_eq!(
        resolve_wire_device(&fixture.state, &fixture.device_a, NOW),
        Err(WireRefusal::Unknown)
    );
    fixture.seed_device(&fixture.device_a, None);
    let resolved = resolve_wire_device(&fixture.state, &fixture.device_a, NOW).expect("known");
    assert_eq!(resolved.wire_id, fixture.device_a);
    assert_eq!(resolved.peer_id, fixture.device_a);

    // Strict workspace without grant: PolicyDenied; after the admin grants it: resolved.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let router = summrise_control::serve::router(fixture.state.clone());
        let policy = send(
            &router,
            axum::http::Method::POST,
            "/workspace/policy",
            Some(json!({ "policy": "strict" })),
            Some(fixture.admin()),
            &[],
        )
        .await;
        assert_eq!(policy.status, axum::http::StatusCode::OK);
        assert_eq!(
            resolve_wire_device(&fixture.state, &fixture.device_a, NOW),
            Err(WireRefusal::PolicyDenied)
        );
        let grant = send(
            &router,
            axum::http::Method::POST,
            "/workspace/grants",
            Some(json!({ "device_id": fixture.device_a })),
            Some(fixture.admin()),
            &[],
        )
        .await;
        assert_eq!(grant.status, axum::http::StatusCode::OK);
        assert!(resolve_wire_device(&fixture.state, &fixture.device_a, NOW).is_ok());
    });
    let _ = workspace;
}

fn bearer_hex(envelope: &GrantEnvelope) -> String {
    hex::encode(&serde_json::to_vec(envelope).unwrap())
}

fn grant_envelope(grant: Grant, signature: &[u8; 64]) -> GrantEnvelope {
    GrantEnvelope {
        grant,
        signature: hex::encode(signature),
    }
}

#[test]
fn verify_grant_bearer_accepts_subkey_and_legacy_root_grants_and_refuses_closed() {
    let fixture = tenant("tok-grantbearer");
    fixture.seed_device(&fixture.device_a, None);
    fixture.seed_device(&fixture.device_b, None);

    // A subkey-signed child grant: accepted, with the certificate the forwarder carries.
    let signed = fixture
        .role
        .mint_grant(&fixture.device_a, vec!["files.read".into()], 60, false, NOW)
        .expect("subkey grant mints");
    let envelope = GrantEnvelope {
        grant: signed.grant.clone(),
        signature: hex::encode(&signed.signature.to_bytes()),
    };
    let (verified, certificate) = verify_grant_bearer(
        &fixture.state,
        &bearer_hex(&envelope),
        &fixture.device_a,
        NOW + 1_000,
    )
    .expect("subkey grant bearer verifies");
    assert_eq!(verified.grant.device_id, fixture.device_a);
    let certificate = certificate.expect("subkey authority carries its certificate");
    assert_eq!(certificate.epoch, 1);
    assert_eq!(
        certificate.public_key().unwrap(),
        fixture.subkey.verifying_key()
    );
    certificate
        .verify_root_signature(&fixture.root_vk())
        .expect("the certificate chains to the root");

    // Expired.
    assert_eq!(
        verify_grant_bearer(
            &fixture.state,
            &bearer_hex(&envelope),
            &fixture.device_a,
            NOW + 61_000
        ),
        Err(GrantBearerRefusal::GrantExpired)
    );
    // Device mismatch: the grant names another device than the door's.
    assert_eq!(
        verify_grant_bearer(
            &fixture.state,
            &bearer_hex(&envelope),
            &fixture.device_b,
            NOW
        ),
        Err(GrantBearerRefusal::GrantDeviceMismatch)
    );
    // Unknown device row: WorkspaceDenied before any signature work.
    let unknown = Grant {
        device_id: hex::encode(&[0x99u8; 32]),
        tools: vec!["files.read".into()],
        expires_at_ms: NOW + 60_000,
        allow_destructive: false,
        nonce: "ab".repeat(16),
        grant_epoch: 1,
    };
    assert_eq!(
        verify_grant_bearer(
            &fixture.state,
            &bearer_hex(&grant_envelope(unknown, &[0u8; 64])),
            &fixture.device_a,
            NOW
        ),
        Err(GrantBearerRefusal::WorkspaceDenied)
    );
    // Malformed bearer is not parsed as an envelope.
    assert_eq!(
        verify_grant_bearer(&fixture.state, "not-hex!", &fixture.device_a, NOW),
        Err(GrantBearerRefusal::Malformed)
    );
    assert_eq!(
        verify_grant_bearer(&fixture.state, &hex::encode(b"{}"), &fixture.device_a, NOW),
        Err(GrantBearerRefusal::Malformed)
    );
    // Tampered signature: InvalidGrantSignature.
    let mut tampered = signed.grant.clone();
    tampered.tools = vec!["terminal.create".into()];
    let tampered = grant_envelope(tampered, &signed.signature.to_bytes());
    assert_eq!(
        verify_grant_bearer(
            &fixture.state,
            &bearer_hex(&tampered),
            &fixture.device_a,
            NOW
        ),
        Err(GrantBearerRefusal::InvalidGrantSignature)
    );

    // Legacy root-signed grant (epoch 0 = no epoch claim, no subkey): still accepted, no cert.
    let legacy = Grant {
        device_id: fixture.device_a.clone(),
        tools: vec!["files.read".into()],
        expires_at_ms: NOW + 60_000,
        allow_destructive: false,
        nonce: "cd".repeat(16),
        grant_epoch: 0,
    };
    let message = summrise_core::grant::canonical_message(&legacy);
    let root_signature = fixture.root.sign(message.as_bytes());
    let legacy_bytes = hex::encode(
        &serde_json::to_vec(&grant_envelope(legacy, &root_signature.to_bytes())).unwrap(),
    );
    let (verified, certificate) = verify_grant_bearer(
        &fixture.state,
        &legacy_bytes,
        &fixture.device_a,
        NOW + 1_000,
    )
    .expect("legacy root grant still verifies");
    assert_eq!(verified.grant.grant_epoch, 0);
    assert!(
        certificate.is_none(),
        "the root authority carries no subkey certificate"
    );
}

#[test]
fn verify_grant_bearer_refuses_a_stale_epoch_grant_after_a_revocation() {
    let fixture = tenant("tok-stale");
    fixture.seed_device(&fixture.device_a, None);
    fixture.seed_device(&fixture.device_b, None);
    let signed = fixture
        .role
        .mint_grant(&fixture.device_a, vec!["files.read".into()], 60, false, NOW)
        .expect("grant mints at epoch 1");
    let envelope = GrantEnvelope {
        grant: signed.grant,
        signature: hex::encode(&signed.signature.to_bytes()),
    };
    // Remove an unrelated device: the workspace epoch moves to 2.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let removed = rt.block_on(fixture.role.remove_device(
        &fixture.device_b,
        NOW + 10,
        fixture.audit.as_ref(),
    ));
    assert!(removed.is_ok(), "device removal succeeds: {removed:?}");
    assert_eq!(fixture.role.grant_epoch(), 2);
    assert_eq!(
        verify_grant_bearer(
            &fixture.state,
            &bearer_hex(&envelope),
            &fixture.device_a,
            NOW + 20
        ),
        Err(GrantBearerRefusal::StaleEpoch)
    );
}

fn candidate(kind: summrise_mesh::CandidateKind, addr: &str) -> summrise_mesh::Candidate {
    summrise_mesh::Candidate::new(kind, addr, NOW)
}

#[test]
fn prepare_mints_a_sixty_second_child_grant_and_hub_issued_route() {
    let fixture = tenant("tok-prepare");
    fixture.seed_device(&fixture.device_a, None);
    fixture.seed_device(&fixture.device_b, None);
    let (_, secret) = fixture.create_token(
        "fleet",
        TokenScope::Devices(vec![fixture.device_a.clone()]),
        &["files.read", "terminal.create"],
        Some(1),
        Some(Role::Operator),
        None,
    );
    let facts = authenticate_token(&fixture.state, &secret, NOW).unwrap();
    assert!(!facts.allow_destructive);
    let target = DeviceRef {
        wire_id: fixture.device_a.clone(),
        name: None,
        peer_id: fixture.device_a.clone(),
    };
    fixture.broker.answer(vec![
        candidate(summrise_mesh::CandidateKind::Udp, "192.0.2.10:41000"),
        candidate(summrise_mesh::CandidateKind::Tcp, "192.0.2.10:41001"),
    ]);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let prepared = rt
        .block_on(prepare(&fixture.state, &facts, &target, NOW + 5_000))
        .expect("prepare succeeds");

    // The child grant: 60 s, the token's tools, target peer, epoch 1, subkey-signed.
    assert_eq!(prepared.grant.grant.device_id, fixture.device_a);
    assert_eq!(
        prepared.grant.grant.tools,
        vec!["files.read", "terminal.create"]
    );
    assert_eq!(prepared.grant.grant.expires_at_ms, NOW + 5_000 + 60_000);
    assert_eq!(prepared.grant.grant.grant_epoch, 1);
    assert!(!prepared.grant.grant.allow_destructive);
    let certificate: SubkeyCertificate = prepared.grant_subkey.clone().expect("subkey certificate");
    assert_eq!(certificate.epoch, 1);
    certificate
        .verify_root_signature(&fixture.root_vk())
        .unwrap();
    let grant_common = summrise_core::grant::canonical_message(&prepared.grant.grant);
    let subkey_wk = fixture.subkey.verifying_key();
    subkey_wk
        .verify_strict(
            grant_common.as_bytes(),
            &parse_signature(&prepared.grant.signature),
        )
        .expect("the child grant verifies under the epoch subkey");
    assert_eq!(prepared.target, target);

    // The route: caller hub, target A, mcp://<peer>, 30 s, 16-hex id, broker candidates in order.
    let route = prepared
        .route
        .as_ref()
        .expect("a non-hub target gets a route");
    assert_eq!(route.envelope.route_grant.caller, fixture.hub_id);
    assert_eq!(route.envelope.route_grant.target, fixture.device_a);
    assert_eq!(
        route.envelope.route_grant.workspace,
        fixture.workspace_id.as_hex()
    );
    assert_eq!(
        route.envelope.route_grant.service.scheme,
        summrise_protocol::UriScheme::Mcp
    );
    assert_eq!(
        route.envelope.route_grant.service.name.as_str(),
        fixture.device_a
    );
    assert_eq!(route.envelope.route_grant.id.len(), 16);
    assert!(route
        .envelope
        .route_grant
        .id
        .chars()
        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    assert_eq!(route.envelope.route_grant.issued_at_ms, NOW + 5_000);
    assert_eq!(
        route.envelope.route_grant.expires_at_ms,
        NOW + 5_000 + 30_000
    );
    assert_eq!(route.envelope.route_grant.grant_epoch, 1);
    let kinds: Vec<&str> = route
        .envelope
        .route_grant
        .candidates
        .iter()
        .map(|c| c.kind.as_str())
        .collect();
    let addrs: Vec<&str> = route
        .envelope
        .route_grant
        .candidates
        .iter()
        .map(|c| c.addr.as_str())
        .collect();
    assert_eq!(kinds, vec!["udp", "tcp"]);
    assert_eq!(addrs, vec!["192.0.2.10:41000", "192.0.2.10:41001"]);
    let route_cert = route
        .subkey
        .clone()
        .expect("the route carries its certificate");
    assert_eq!(route_cert.epoch, 1);
    let route_sig = parse_signature(&route.envelope.signature);
    subkey_wk
        .verify_strict(route.envelope.canonical_message().as_bytes(), &route_sig)
        .expect("the route verifies under the epoch subkey");
    // The fake broker was asked once for the target peer.
    assert_eq!(
        fixture.broker.calls(),
        vec![(
            "http://broker.invalid:8080".to_owned(),
            fixture.device_a.clone()
        )]
    );

    // A hub-self target gets a grant and no route (the entry serves the hub locally).
    let hub_row = fixture
        .role
        .devices
        .lock()
        .unwrap()
        .get_for(&fixture.hub_id, &fixture.workspace_id)
        .cloned()
        .expect("hub row");
    let hub_target = DeviceRef {
        wire_id: hub_row.id.clone(),
        name: hub_row.name.clone(),
        peer_id: hub_row.public_key.clone(),
    };
    let hub_prepared = rt
        .block_on(prepare(&fixture.state, &facts, &hub_target, NOW + 5_000))
        .expect("hub-self prepare succeeds");
    assert!(hub_prepared.route.is_none());
    assert_eq!(hub_prepared.grant.grant.device_id, fixture.hub_id);
    let calls_before = fixture.broker.calls().len();
    assert_eq!(calls_before, 1, "no broker lookup for the hub's own device");
}

fn parse_signature(hex_sig: &str) -> ed25519_dalek::Signature {
    let bytes = hex::decode_64(hex_sig).expect("64-byte signature hex");
    ed25519_dalek::Signature::from_bytes(&bytes)
}

#[test]
fn prepare_refuses_unavailable_for_unregistered_mismatched_revoked_and_brokerless_targets() {
    let fixture = tenant("tok-prepare-refuse");
    fixture.seed_device(&fixture.device_a, None);
    fixture.seed_device(&fixture.device_b, None);
    let facts = facts_for(&fixture, &fixture.device_a);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let known = DeviceRef {
        wire_id: fixture.device_a.clone(),
        name: None,
        peer_id: fixture.device_a.clone(),
    };

    // Unregistered target.
    let unknown = DeviceRef {
        wire_id: hex::encode(&[0xaa; 32]),
        name: None,
        peer_id: hex::encode(&[0xaa; 32]),
    };
    assert!(matches!(
        rt.block_on(prepare(&fixture.state, &facts, &unknown, NOW)),
        Err(PrepareRefusal::Unavailable)
    ));
    // Target whose DeviceRef peer id disagrees with the registry row: no grant is minted.
    let mismatched = DeviceRef {
        wire_id: fixture.device_a.clone(),
        name: None,
        peer_id: fixture.device_b.clone(),
    };
    assert!(matches!(
        rt.block_on(prepare(&fixture.state, &facts, &mismatched, NOW)),
        Err(PrepareRefusal::Unavailable)
    ));
    // Revoked target.
    fixture.role.revoke_peer(&fixture.device_a, 1, NOW).unwrap();
    assert!(matches!(
        rt.block_on(prepare(&fixture.state, &facts, &known, NOW + 1)),
        Err(PrepareRefusal::Unavailable)
    ));
    let _ = (&fixture.broker, &fixture.workspace_id);

    // No broker candidates: Unavailable, never an unverified route.
    let fixture = tenant("tok-prepare-empty");
    fixture.seed_device(&fixture.device_a, None);
    let facts = facts_for(&fixture, &fixture.device_a);
    let known = DeviceRef {
        wire_id: fixture.device_a.clone(),
        name: None,
        peer_id: fixture.device_a.clone(),
    };
    assert!(
        matches!(
            rt.block_on(prepare(&fixture.state, &facts, &known, NOW)),
            Err(PrepareRefusal::Unavailable)
        ),
        "an empty broker answer cannot mint a route"
    );
    fixture
        .broker
        .fail(summrise_control::serve::RouteBrokerError::Timeout);
    assert!(matches!(
        rt.block_on(prepare(&fixture.state, &facts, &known, NOW)),
        Err(PrepareRefusal::Unavailable)
    ));
    assert_eq!(
        PrepareRefusal::Unavailable.status(),
        axum::http::StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(PrepareRefusal::Unavailable.code(), "unavailable");
}

#[test]
fn prepare_never_falls_back_to_the_root_when_the_epoch_subkey_is_stale() {
    let fixture = tenant("tok-prepare-stale");
    fixture.seed_device(&fixture.device_a, None);
    fixture.seed_device(&fixture.device_c, None);
    let facts = facts_for(&fixture, &fixture.device_a);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    // Remove C: the workspace epoch advances to 2, but no epoch-2 subkey certificate exists.
    rt.block_on(
        fixture
            .role
            .remove_device(&fixture.device_c, NOW + 10, fixture.audit.as_ref()),
    )
    .expect("removal succeeds");
    assert_eq!(fixture.role.grant_epoch(), 2);
    let target = DeviceRef {
        wire_id: fixture.device_a.clone(),
        name: None,
        peer_id: fixture.device_a.clone(),
    };
    assert!(
        matches!(
            rt.block_on(prepare(&fixture.state, &facts, &target, NOW + 20)),
            Err(PrepareRefusal::Unavailable)
        ),
        "a stale subkey refuses closed; there is no root fallback"
    );
}

#[test]
fn record_used_moves_last_used_and_record_denied_writes_one_audit_row() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let fixture = Fixture::new("tok-record", Some("http://broker.invalid:8080")).await;
        let (meta, _secret) = fixture.create_token(
            "tracked",
            TokenScope::Device(fixture.device_a.clone()),
            &["files.read"],
            Some(1),
            Some(Role::Admin),
            None,
        );
        assert_eq!(meta.last_used_ms, None);
        record_used(&fixture.state, &meta.id, NOW + 1_234);
        let listed = fixture
            .role
            .tokens
            .lock()
            .unwrap()
            .list_for(&fixture.workspace_id);
        let found = listed.iter().find(|row| row.id == meta.id).unwrap();
        assert_eq!(found.last_used_ms, Some(NOW + 1_234));
        // An unknown id is a silent no-op.
        record_used(&fixture.state, "no-such-token", NOW + 2_000);

        record_denied(
            &fixture.state,
            "trace-1",
            Some(meta.id.as_str()),
            "expired_api_token",
        )
        .await;
        record_denied(&fixture.state, "", None, "unknown_device").await;
        record_denied(
            &fixture.state,
            "trace-3",
            Some(meta.id.as_str()),
            "workspace_policy_denied",
        )
        .await;
        let rows = fixture.rows().await;
        let denied: Vec<&Value> = rows.iter().filter(|row| row["kind"] == "denied").collect();
        assert_eq!(denied.len(), 3, "{denied:?}");
        // newest first: the last call is rows[0] in filtering order.
        let by_detail = |detail: &str| {
            denied
                .iter()
                .find(|row| row["detail"] == detail)
                .unwrap_or_else(|| panic!("no denied row for {detail}: {denied:?}"))
        };
        let expired = by_detail("expired_api_token");
        assert_eq!(expired["status"], 401);
        assert_eq!(expired["token_id"], meta.id);
        assert_eq!(expired["caller"], "client");
        assert_eq!(expired["trace"], "trace-1");
        let unknown = by_detail("unknown_device");
        assert_eq!(unknown["status"], 404);
        assert!(unknown["token_id"].is_null());
        assert!(unknown["trace"].is_null());
        assert!(unknown["caller"].is_null());
        let policy = by_detail("workspace_policy_denied");
        assert_eq!(policy["status"], 403);
        assert_eq!(policy["token_id"], meta.id);
    });
}

#[test]
fn control_config_defaults_the_login_code_ttl_to_two_minutes() {
    assert_eq!(ControlConfig::default().login_code_ttl_ms, 120_000);
    let cfg = ControlConfig::default();
    assert_eq!(
        cfg.login_code_ttl_ms,
        ControlConfig::default().login_code_ttl_ms
    );
}

// Keep unused imports honest if the test set is trimmed.
#[allow(dead_code)]
fn _type_anchors(
    _: Principal,
    _: PrincipalId,
    _: ClaimRole,
    _: WorkspacePolicy,
    _: fn(&RouteGrantEnvelope),
    _: Caller,
) {
}
