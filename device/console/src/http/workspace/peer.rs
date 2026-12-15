//! The peer door: `/peer/resolve` admits one node to a service another node registered, and mints
//! the signed route when this console can name the target's way in.
//!
//! Split from `http/workspace.rs` (its first cut): the caller extractor, the resolve handler and
//! its route grant. `http/workspace.rs` re-exports the handler, so the router keeps reading
//! `workspace::resolve_peer`.

use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use summrise_protocol::{ServiceName, ServiceRef, UriScheme};

use crate::audit::Caller;
use crate::auth::random_32;
use crate::directory::D2dResolution;
use crate::hex;
use crate::http::{live_token, ApiError, AppState, AuditFacts, TokenRefusal};
use crate::workspace::{Role, WorkspaceId};

/// The caller of the peer door: the one node a device token names, or an operator session.
pub(crate) struct PeerCaller {
    /// The workspace the caller acts in. A token's is this console's; a session carries its own
    /// (which the session store already refused unless it is this workspace's).
    workspace: WorkspaceId,
    /// The role the credential carries: a member may not call a service.
    role: Role,
    /// The calling node, when the credential is a device token scoped to exactly one machine.
    node: Option<String>,
    /// The permanent token record that authenticated the call, when one did.
    token_id: Option<String>,
    /// The token's own tool list: it narrows the services this caller may ask for. `None` for a
    /// session, whose role is the whole question.
    tools: Option<Vec<String>>,
}

#[axum::async_trait]
impl axum::extract::FromRequestParts<AppState> for PeerCaller {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        if let Some(token) = crate::mcp::bearer_value(&parts.headers) {
            if token.starts_with(crate::tokens::TOKEN_PREFIX) {
                let record = match live_token(state, token) {
                    Ok(record) => record,
                    Err(TokenRefusal::Unauthenticated(detail)) => {
                        return Err(state
                            .refuse_as(None, ApiError::unauthorized(), detail)
                            .await)
                    }
                    Err(_) => {
                        return Err(state
                            .refuse_as(None, ApiError::unauthorized(), "unauthorized")
                            .await)
                    }
                };
                let ids = record
                    .device_ids
                    .clone()
                    .unwrap_or_else(|| vec![record.device_id.clone()]);
                // A node is exactly one machine. An aggregate token is an operator credential,
                // not a caller that could be told apart from the node it names.
                if ids.len() != 1 {
                    return Err(state
                        .deny(None, ApiError::forbidden("caller_not_a_node"))
                        .await);
                }
                return Ok(Self {
                    workspace: state.workspace_id(),
                    role: record.role.unwrap_or(Role::Operator),
                    node: ids.into_iter().next(),
                    token_id: Some(record.id),
                    tools: Some(record.tools),
                });
            }
        }
        if let Some(session) = state.session_from(&parts.headers) {
            return Ok(Self {
                workspace: session.workspace,
                role: session.role,
                node: None,
                token_id: None,
                tools: None,
            });
        }
        Err(state
            .refuse_as(None, ApiError::unauthorized(), "unauthorized")
            .await)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PeerResolve {
    service: String,
    /// The one device the caller named, in the 64-lowercase-hex peer id space a signed route's
    /// target lives in. Absent on a service-only ask (the one-holder rule decides, as before);
    /// present, the door answers for that device alone and never falls back to another holder.
    /// An ill-shaped value is not its own error: it collapses to the same bare refusal an
    /// unknown device gets, so this door stays no enumeration oracle.
    #[serde(default)]
    device: Option<String>,
}

/// Whether a named device is a canonical mesh peer id: 64 lowercase hex characters, the same
/// spelling `http::fleet` checks before treating a path id as a peer id.
fn is_canonical_peer_id(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

/// `POST /peer/resolve`: one node asks to reach a service another node registered.
///
/// One authentication, one tenancy decision ([`Workspace::admits_service`]), one audit row. The
/// directory resolves the name inside this console's workspace only; the workspace admits the
/// caller by profile and service ACL (same workspace) or by exactly one explicit share (another
/// workspace); the credential's own tool list narrows either. A refusal is a bare wire code - it
/// names no node, no service it did not receive and no workspace.
pub(crate) async fn resolve_peer(
    State(app): State<AppState>,
    caller: PeerCaller,
    Json(request): Json<PeerResolve>,
) -> Response {
    let Ok(service) = ServiceName::parse(&request.service) else {
        return app
            .deny(None, ApiError::bad_request("invalid_service"))
            .await
            .into_response();
    };
    let tool_allows = caller
        .tools
        .as_ref()
        .is_none_or(|tools| tools.iter().any(|tool| tool == service.as_str()));
    let workspace = app.workspace();
    // Each refusal is (wire code, audit detail): a revoked target collapses to the same wire
    // answer as an unknown name, while the door's one row still says why.
    let decided: Result<String, (&'static str, &'static str)> = if !caller.role.may_call_services()
    {
        Err(("operator_required", "operator_required"))
    } else if !tool_allows {
        Err(("tool_not_permitted", "tool_not_permitted"))
    } else {
        // A named device is resolved by its own row alone: no holder scan, no ambiguity, no
        // fallback to another holder. An ill-shaped name never reaches the directory and
        // answers exactly like an unknown device below.
        let resolution = match request.device.as_deref() {
            Some(device) if is_canonical_peer_id(device) => {
                app.channels
                    .resolve_peer_device(&workspace.id, device, &service, |device_id| {
                        workspace.admits_service(&caller.workspace, device_id, service.as_str())
                    })
            }
            Some(_) => D2dResolution::Unknown,
            None => app
                .channels
                .resolve_peer(&workspace.id, &service, |device_id| {
                    workspace.admits_service(&caller.workspace, device_id, service.as_str())
                }),
        };
        match resolution {
            // A revoked identity is no route at all: same wire answer as an unknown name, its
            // own denial detail, and no device id or RouteGrant leaves this door.
            D2dResolution::Resolved(device_id) if app.revocations().is_revoked(&device_id) => {
                Err(("workspace_policy_denied", "revoked_peer"))
            }
            D2dResolution::Resolved(device_id) => Ok(device_id),
            D2dResolution::Ambiguous(_) => Err(("ambiguous_service", "ambiguous_service")),
            // An unadmitted holder and an unknown name are the same answer.
            D2dResolution::Unknown => Err(("workspace_policy_denied", "workspace_policy_denied")),
        }
    };
    match decided {
        Ok(device_id) => {
            app.record_facts(AuditFacts {
                kind: "peer.resolve",
                device_id: Some(&device_id),
                status: StatusCode::OK,
                detail: Some("resolved"),
                tool: Some(service.as_str()),
                token_id: caller.token_id.as_deref(),
                caller: Some(if caller.node.is_some() {
                    Caller::Client
                } else {
                    Caller::Console
                }),
                trace: None,
                txn: None,
                machine_seq: None,
            })
            .await;
            // The route is additive: the same one decision and the same one row, plus a signed
            // routing fact when this console can name the target's way in.
            let route = if crate::router::route_grant_on() {
                peer_route(&app, &caller, &service, &device_id).await
            } else {
                None
            };
            let mut answer = json!({ "resolution": "resolved", "device": device_id });
            attach_route(&mut answer, route);
            Json(answer).into_response()
        }
        Err((code, detail)) => {
            app.record_facts(AuditFacts {
                kind: "denied",
                device_id: None,
                status: StatusCode::FORBIDDEN,
                detail: Some(detail),
                tool: Some(service.as_str()),
                token_id: caller.token_id.as_deref(),
                caller: Some(if caller.node.is_some() {
                    Caller::Client
                } else {
                    Caller::Console
                }),
                trace: None,
                txn: None,
                machine_seq: None,
            })
            .await;
            ApiError::forbidden(code).into_response()
        }
    }
}

/// The signed route for one resolved peer, when this console can name a way in.
///
/// This is not a second decision: the peer door already resolved and admitted the target and
/// writes its one row either way. The grant only says *where* the admitted caller may dial it, and
/// the target still runs its one admission pass. `None` - no node identity, no broker view, no
/// candidate, or a value the wire reader refuses - leaves the door's existing answer exactly as it
/// was, so no new refusal code and no name is ever invented here.
///
/// A configured epoch subkey that does not chain for this route's epoch yields no route at all -
/// never a root-signed one: the answer keeps its existing no-route degradation.
async fn peer_route(
    app: &AppState,
    caller: &PeerCaller,
    service: &ServiceName,
    target: &str,
) -> Option<crate::router::IssuedRoute> {
    use summrise_protocol::route::{
        CandidateKind as RouteCandidateKind, RouteCandidate, MAX_ROUTE_CANDIDATES,
    };

    use crate::router::{issue_route_for_configured, TargetGrantInput, PEER_ROUTE_TTL_MS};

    // An operator session is not a node: a route names the peer id the mesh authenticates, and
    // only a device token carries one.
    let caller_peer = caller.node.as_deref()?;
    // No RouteGrant to a revoked target, whatever resolved it: the snapshot is checked at the
    // one minting site as well as at the door that resolved the name.
    if app.revocations().is_revoked(target) {
        return None;
    }
    let broker = app.mesh_broker.as_deref()?;
    let now_ms = (app.now)();
    // The broker is candidate liveness, never presence: the directory already said the target is
    // online, and this only reads the addresses a dial would try.
    let registered = summrise_mesh::lookup_candidates(
        broker,
        target,
        now_ms,
        Duration::from_secs(3),
        &app.mesh_broker_trust,
    )
    .await
    .ok()?;
    let candidates: Vec<RouteCandidate> = registered
        .iter()
        .take(MAX_ROUTE_CANDIDATES)
        .map(|candidate| {
            let kind = match candidate.kind {
                summrise_mesh::rendezvous::CandidateKind::Udp => RouteCandidateKind::Udp,
                summrise_mesh::rendezvous::CandidateKind::Tcp => RouteCandidateKind::Tcp,
            };
            RouteCandidate::new(kind, &candidate.addr)
        })
        .collect::<Result<_, _>>()
        .ok()?;
    if candidates.is_empty() {
        return None;
    }
    // One-shot id from the console's one CSPRNG: a route is a routing fact, not a bearer secret,
    // but a second use of the same id must still be refusable.
    let id = hex::encode(&random_32()[..8]);
    let workspace = caller.workspace.as_hex();
    issue_route_for_configured(
        TargetGrantInput {
            target,
            service: ServiceRef::new(UriScheme::Mcp, service.clone()),
            workspace: &workspace,
            caller: caller_peer,
            grant_epoch: app.workspace().grant_epoch,
            id: &id,
            candidates: &candidates,
            now_ms,
            ttl_ms: PEER_ROUTE_TTL_MS,
        },
        &app.grant_key,
        app.subkey.as_ref(),
    )
    .ok()
}

/// Attach one issued route to a resolution answer.
///
/// The envelope is the `route` member; when a subkey signed, its certificate rides beside it under
/// the same member name the entry's route verifier reads. No route leaves the answer exactly as the
/// door always answered it; a value that cannot serialize keeps the same no-route degradation.
fn attach_route(answer: &mut Value, issued: Option<crate::router::IssuedRoute>) {
    let Some(issued) = issued else {
        return;
    };
    match serde_json::to_value(&issued.envelope) {
        Ok(value) => {
            answer["route"] = value;
            if let Some(certificate) = &issued.subkey {
                answer["subkey"] = certificate.to_value();
            }
        }
        Err(_) => eprintln!("summrise-console: the peer route did not serialize"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use ed25519_dalek::{Signature, SigningKey};
    use summrise_protocol::route::{CandidateKind, RouteCandidate};

    use crate::http::workspace_test_support::{Fixture, GRANT_SEED, START_MS, SUBKEY_SEED};
    use crate::workspace::Role;

    /// The peer id the test route names as target: the 0x44 identity's Ed25519 public key, the
    /// same id the broker candidate below is registered under.
    fn target() -> String {
        hex::encode(
            SigningKey::from_bytes(&[0x44; 32])
                .verifying_key()
                .as_bytes(),
        )
    }

    /// The caller node every test presents: a fixed 64-hex device id.
    fn caller_id() -> String {
        "55".repeat(32)
    }

    /// The certificate the subkey fixture configures: the root signs the 0x33 subkey for the
    /// new workspace's epoch 1.
    fn certificate() -> summrise_protocol::SubkeyCertificate {
        summrise_protocol::sign_subkey(
            &SigningKey::from_bytes(&GRANT_SEED),
            1,
            &SigningKey::from_bytes(&SUBKEY_SEED).verifying_key(),
            START_MS,
        )
    }

    fn service() -> ServiceName {
        ServiceName::parse("terminal.read").expect("a service name")
    }

    /// The one route envelope the attach test feeds the answer assembly.
    fn envelope() -> summrise_protocol::route::RouteGrantEnvelope {
        let candidate =
            RouteCandidate::new(CandidateKind::Tcp, "127.0.0.1:51820").expect("a candidate");
        crate::router::issue_route_for(
            crate::router::TargetGrantInput {
                target: &target(),
                service: ServiceRef::new(UriScheme::Mcp, service()),
                workspace: &"ab".repeat(16),
                caller: &caller_id(),
                grant_epoch: 1,
                id: &"ef".repeat(8),
                candidates: &[candidate],
                now_ms: START_MS,
                ttl_ms: crate::router::PEER_ROUTE_TTL_MS,
            },
            &SigningKey::from_bytes(&GRANT_SEED),
        )
        .expect("a root-signed route")
    }

    #[test]
    fn the_route_answer_carries_the_certificate_sibling_only_when_a_subkey_signed() {
        let signed = envelope();
        let route_value = serde_json::to_value(&signed).expect("the route is JSON");
        let certificate = certificate();

        let mut with_subkey = json!({ "resolution": "resolved", "device": target() });
        attach_route(
            &mut with_subkey,
            Some(crate::router::IssuedRoute {
                envelope: signed,
                subkey: Some(certificate.clone()),
            }),
        );
        assert_eq!(with_subkey["route"], route_value);
        assert_eq!(with_subkey["subkey"], certificate.to_value());

        // No subkey configured: the answer is exactly the old one, with the route only.
        let mut root = json!({ "resolution": "resolved", "device": target() });
        attach_route(
            &mut root,
            Some(crate::router::IssuedRoute {
                envelope: envelope(),
                subkey: None,
            }),
        );
        assert!(root.get("route").is_some());
        assert!(root.get("subkey").is_none(), "the root path adds no member");

        // No route at all: the door's existing answer, byte for byte.
        let mut none = json!({ "resolution": "resolved", "device": target() });
        attach_route(&mut none, None);
        assert_eq!(
            none,
            json!({ "resolution": "resolved", "device": target() })
        );
    }

    /// Register one candidate for the 0x44 target at a real loopback broker, as the entry route
    /// tests do: the peer route reads exactly this view.
    async fn broker_with_target_candidate() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a broker listener");
        let addr = listener.local_addr().expect("the broker's address");
        tokio::spawn(async move {
            axum::serve(listener, summrise_mesh::Broker::new().router())
                .await
                .expect("the test broker serves");
        });
        let url = format!("http://{addr}");
        let peer = summrise_mesh::Identity::from_private_bytes([0x44; 32]);
        let candidate = summrise_mesh::rendezvous::Candidate::new(
            summrise_mesh::rendezvous::CandidateKind::Udp,
            "127.0.0.1:51820",
            START_MS,
        );
        summrise_mesh::Rendezvous::with_clock(peer, vec![candidate], 30_000, || START_MS)
            .register(&url)
            .await
            .expect("the target registers at the broker");
        url
    }

    fn caller_for(app: &AppState) -> PeerCaller {
        PeerCaller {
            workspace: app.workspace_id(),
            role: Role::Operator,
            node: Some(caller_id()),
            token_id: None,
            tools: None,
        }
    }

    #[tokio::test]
    async fn the_peer_route_mints_with_the_configured_subkey_and_never_falls_back_after_a_bump() {
        let mut fixture = Fixture::new("peer-route-subkey-mint");
        fixture.config.mesh_broker = Some(broker_with_target_candidate().await);
        fixture.reload();
        fixture.with_subkey();

        let app = fixture.console.app();
        assert!(app.subkey.is_some(), "the fixture configured one");
        let caller = caller_for(&app);
        let issued = peer_route(&app, &caller, &service(), &target())
            .await
            .expect("a broker candidate signs one route");
        assert_eq!(
            issued.subkey,
            Some(certificate()),
            "the configured certificate rides with the route"
        );
        let signature =
            Signature::from_bytes(&crate::hex::decode_64(&issued.envelope.signature).expect("hex"));
        SigningKey::from_bytes(&SUBKEY_SEED)
            .verifying_key()
            .verify_strict(issued.envelope.canonical_message().as_bytes(), &signature)
            .expect("the configured subkey signed the route");
        assert!(
            SigningKey::from_bytes(&GRANT_SEED)
                .verifying_key()
                .verify_strict(issued.envelope.canonical_message().as_bytes(), &signature,)
                .is_err(),
            "never the root"
        );

        // A workspace epoch bump in force before its renewal lands the epoch-2 certificate: the
        // mint refuses closed, so the door emits no route at all - never a root-signed one.
        app.workspace.lock().unwrap().grant_epoch = 2;
        assert!(
            peer_route(&app, &caller, &service(), &target())
                .await
                .is_none(),
            "no root-signed fallback route after the certificate's epoch is stale"
        );
    }

    #[tokio::test]
    async fn the_peer_route_without_a_subkey_is_the_root_signed_route() {
        let mut fixture = Fixture::new("peer-route-root");
        fixture.config.mesh_broker = Some(broker_with_target_candidate().await);
        fixture.reload();

        let app = fixture.console.app();
        assert!(app.subkey.is_none(), "no subkey configured");
        let issued = peer_route(&app, &caller_for(&app), &service(), &target())
            .await
            .expect("a broker candidate signs one route");
        assert_eq!(issued.subkey, None, "the root path carries no certificate");
        let signature =
            Signature::from_bytes(&crate::hex::decode_64(&issued.envelope.signature).expect("hex"));
        SigningKey::from_bytes(&GRANT_SEED)
            .verifying_key()
            .verify_strict(issued.envelope.canonical_message().as_bytes(), &signature)
            .expect("the grant key signed the root path");
    }
}
