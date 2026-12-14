//! The signed-route arm of the entry door: `route.grant`.
//!
//! Split from `entry.rs` (second cut). The assertion is verified against this console's root
//! key, exactly one holder of the asked service is resolved, and one route is signed to it - the
//! gate order in the docs below is the security argument. `check_proof_binding` is the pure
//! binding check the named and the null-target asks share.

use super::*;

/// Whether a holder proof is bound to the device resolution settled on: the proof's signed
/// target must be exactly `mcp:<resolved>`. One function for the named and the null-target
/// asks alike - the same code, the same refusal, the same zero-issuance path - so the named
/// form's binding stays directly testable behind [`summrise_protocol::EntryCall::validate`]'s
/// earlier same-shaped check.
pub(crate) fn check_proof_binding(proof_target: &str, resolved: &str) -> Result<(), &'static str> {
    if proof_target == format!("mcp:{resolved}") {
        Ok(())
    } else {
        Err("bad_proof")
    }
}

/// `route.grant`: verify the caller's credential, resolve exactly one holder of the asked
/// service, and sign one route to it through the router's only signer.
///
/// The gate order is the security argument and does not move: the assertion is verified
/// (root signature first, then workspace/window/current-epoch, then the hash-bound holder
/// proof and its freshness) before any field of it is believed; resolution settles the one
/// target; only then is the proof bound to that target, the signed audience matched against
/// it, and the asked service narrowed by the assertion's own service list. `target: null`
/// means "resolve exactly one for me", never "all of them": the aggregate `POST /mcp/all`
/// door is the Control plane's own fan-out and never constructs this path, and a route grant
/// names one target and one service by shape. Every refusal is one closed code, no `route`
/// key, no second audit row, and no field value echoed back.
pub(super) async fn route_grant(app: &AppState, caller: &str, body: &Value) -> EntryReply {
    let now_ms = (app.now)();
    let Some(service_text) = body
        .get("service")
        .and_then(Value::as_str)
        .map(str::to_owned)
    else {
        return EntryReply::refused("malformed");
    };
    let Some(svc) = ServiceName::parse(&service_text).ok() else {
        return EntryReply::refused("malformed");
    };
    let named_target = body
        .get("target")
        .and_then(Value::as_str)
        .map(str::to_owned);
    // The shapes were closed by `validate`; a parse failure here is the same malformed answer.
    let Ok(assertion) = body
        .get("assertion")
        .ok_or(())
        .and_then(|value| AssertionEnvelope::from_value(value).map_err(|_| ()))
    else {
        return EntryReply::refused("malformed");
    };
    let Ok(proof) = body
        .get("proof")
        .ok_or(())
        .and_then(|value| ProofEnvelope::from_value(value).map_err(|_| ()))
    else {
        return EntryReply::refused("malformed");
    };

    // Gate (iii), D1-D4: what the root signed, bound to this holder, still fresh.
    let verified = match verify_credential(app, &assertion, &proof, now_ms) {
        Ok(verified) => verified,
        Err(code) => return EntryReply::refused(code),
    };
    let claims = &verified.assertion.assertion;

    let workspace = app
        .workspace
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    let workspace_id = workspace.id;

    // Gate (iv): resolve exactly one. A named target is filtered to itself before the router
    // sees it (its proof binding is not consulted when it is not even a holder); a null
    // target resolves over every current holder and only an exactly-one answer signs.
    let holders = app.channels.route_service(&workspace_id, &svc);
    let holders4: Vec<String> = match &named_target {
        Some(target) => {
            if holders.contains(target) {
                vec![target.clone()]
            } else {
                return EntryReply::refused("not_resolved");
            }
        }
        None => holders,
    };
    let devices: Vec<ResolveDevice> = app
        .devices
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .list_for(&workspace_id)
        .into_iter()
        .map(|device| ResolveDevice {
            id: device.id,
            name: device.name,
        })
        .collect();
    let allowed: Vec<String> = devices.iter().map(|device| device.id.clone()).collect();
    let request = ResolveRequest::V1(ResolveRequestV1::new(ServiceRef::new(
        UriScheme::Mcp,
        svc.clone(),
    )));
    let permits = |id: &str| workspace.permits_device(id);
    let decision = route(RouteInput {
        request: &request,
        scope: &ResolveScope {
            workspace_epoch: workspace.grant_epoch,
            // The verified credential's own epoch, never a stand-in: 0 would skip the
            // router's stale check and the workspace value would mask a D2 miss.
            credential_epoch: claims.grant_epoch,
            allowed: &allowed,
            devices: &devices,
        },
        holders: &holders4,
        permits: &permits,
        revoked: &|id: &str| app.revocations().is_revoked(id),
    });
    let resolved = match decision {
        RouteDecision::Resolved(reply) => match reply.device {
            Some(device) => device,
            None => return EntryReply::refused("not_resolved"),
        },
        _ => return EntryReply::refused("not_resolved"),
    };

    // Gate (ii): both sides are trusted now - the proof verified above, the target resolved.
    if let Err(code) = check_proof_binding(&verified.proof.proof.target, &resolved) {
        return EntryReply::refused(code);
    }

    // Gate (iii), D5: the signed audience must name this resolution. A service audience must
    // name the asked service exactly (stricter than the device verifier's door-prefix match),
    // and a strict policy admits only an assertion narrowed to this one device.
    let audience_ok = if claims.policy == Policy::Strict {
        matches!(&claims.audience, Audience::Device(id) if id == &resolved)
    } else {
        match &claims.audience {
            Audience::Workspace => true,
            Audience::Device(id) => id == &resolved,
            Audience::Service(name) => name == &svc,
        }
    };
    if !audience_ok {
        return EntryReply::refused("bad_proof");
    }

    // Gate (i): the asked service must be inside the assertion's narrowing list. An absent
    // list narrows nothing on the device side, but this issuer fails closed: no list, no
    // route - the caller asks its console for a credential that names the service.
    let service_ok = matches!(&claims.services, Some(list) if list.contains(&svc));
    if !service_ok {
        return EntryReply::refused("service_denied");
    }

    // The route names where to dial: the target's own broker registration, read now. No
    // broker view or an empty/stale answer signs nothing - exactly the peer door's rule,
    // with this door's one closed refusal in place of its silent fallback.
    let Some(broker) = app.mesh_broker.clone() else {
        return EntryReply::refused("not_resolved");
    };
    let registered = match summrise_mesh::lookup_candidates(
        &broker,
        &resolved,
        now_ms,
        std::time::Duration::from_secs(3),
        &app.mesh_broker_trust,
    )
    .await
    {
        Ok(registered) => registered,
        Err(_) => return EntryReply::refused("not_resolved"),
    };
    let candidates: Vec<summrise_protocol::route::RouteCandidate> = registered
        .iter()
        .take(summrise_protocol::route::MAX_ROUTE_CANDIDATES)
        .map(|candidate| {
            let kind = match candidate.kind {
                summrise_mesh::rendezvous::CandidateKind::Udp => {
                    summrise_protocol::route::CandidateKind::Udp
                }
                summrise_mesh::rendezvous::CandidateKind::Tcp => {
                    summrise_protocol::route::CandidateKind::Tcp
                }
            };
            summrise_protocol::route::RouteCandidate::new(kind, &candidate.addr)
        })
        .collect::<Result<Vec<_>, _>>()
        .unwrap_or_default();
    if candidates.is_empty() {
        return EntryReply::refused("not_resolved");
    }

    // One-shot id from the console's one CSPRNG, exactly as the peer door mints it; never
    // the proof's nonce, which keys replay on the holder side, not route identity.
    let id = hex::encode(&auth::random_32()[..8]);
    let workspace_hex = workspace_id.as_hex();
    // The deployment's configured epoch subkey signs when one chains for this epoch; otherwise
    // the root path is the exact old call. A configured subkey that does not chain refuses the
    // route - never a root-signed fallback (the same rule assertion minting already states).
    let issued = issue_route_for_configured(
        TargetGrantInput {
            target: &resolved,
            service: ServiceRef::new(UriScheme::Mcp, svc),
            workspace: &workspace_hex,
            caller,
            grant_epoch: workspace.grant_epoch,
            id: &id,
            candidates: &candidates,
            now_ms,
            // The peer route's lifetime, by the router's one constant: 30s at issue, under
            // the wire's 60s ceiling. The body carries no ttl and none is taken from it.
            ttl_ms: PEER_ROUTE_TTL_MS,
        },
        &app.grant_key,
        app.subkey.as_ref(),
    );
    match issued {
        // The certificate rides beside the envelope when a subkey signed, under the same member
        // name the peer answer and the entry's own verifier already use. Absent, the body is
        // exactly `{"route": ...}` as before.
        Ok(issued) => match serde_json::to_value(&issued.envelope) {
            Ok(route) => {
                let mut body = json!({ "route": route });
                if let Some(certificate) = &issued.subkey {
                    body["subkey"] = certificate.to_value();
                }
                EntryReply::ok(body)
            }
            Err(_) => EntryReply::refused("wire"),
        },
        Err(refusal) => EntryReply::refused(match refusal {
            GrantRefusal::NotResolved => "not_resolved",
            GrantRefusal::WrongDoor => "wrong_door",
            GrantRefusal::TooManyCandidates => "too_many_candidates",
            GrantRefusal::BadTtl => "bad_ttl",
            GrantRefusal::Wire(_) => "wire",
            // The device-side closed code for the same failure: a broken route chain is
            // "unavailable" at the entry, never a root-signed route (Lead ruling, plan Q2).
            GrantRefusal::SubkeyInvalid => "unavailable",
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{
        caller_id, console, console_with_broker, console_with_subkey_and_broker, holder, TempDir,
        NOW, SUBKEY_SEED,
    };
    use super::super::EntryHandler;
    use super::*;

    use crate::http::Console;

    // ---- `route.grant` (C3-5 S1b): the four gates -------------------------------------------

    use ed25519_dalek::{Signer as _, SigningKey};
    use summrise_protocol::principal::{
        HolderProof, PrincipalAssertion, ASSERTION_VERSION, PROOF_VERSION,
    };
    use summrise_protocol::route::RouteGrantEnvelope;

    /// The console root key the test console loaded from its `grant.key` ("22" x 32 hex).
    fn root_key() -> SigningKey {
        SigningKey::from_bytes(&[0x22; 32])
    }

    /// The holder key every route proof here is made with (its public half is `holder()`).
    fn holder_key() -> SigningKey {
        SigningKey::from_bytes(&[0x33; 32])
    }

    /// The mesh peer id a seed names: device ids on this door are raw Ed25519 public keys.
    fn device_id_of(seed: u8) -> String {
        crate::hex::encode(
            SigningKey::from_bytes(&[seed; 32])
                .verifying_key()
                .as_bytes(),
        )
    }

    fn svc(name: &str) -> ServiceName {
        ServiceName::parse(name).expect("a service name")
    }

    /// A claim set the test console's root signs and accepts as-is: current epoch, in-window,
    /// workspace audience under the open policy, narrowed to the two terminal services.
    fn base_claims(app: &AppState) -> PrincipalAssertion {
        PrincipalAssertion {
            v: ASSERTION_VERSION,
            workspace: app.workspace_id().as_hex(),
            principal: PrincipalId::OWNER.as_hex(),
            role: Role::Operator,
            services: Some(vec![svc("terminal.read"), svc("terminal.create")]),
            grant_epoch: 1,
            issued_at_ms: NOW - 60_000,
            expires_at_ms: NOW - 60_000 + 3_600_000,
            audience: Audience::Workspace,
            policy: Policy::Open,
            holder: holder(),
            allow_destructive: false,
            nonce: "aa".repeat(16),
        }
    }

    /// The §3 binding: SHA-256 over the canonical claims, one newline, the root signature hex.
    fn assertion_hash_of(claims: &PrincipalAssertion, signature: &str) -> String {
        let mut hasher = Sha256::new();
        hasher.update(claims.canonical_message().as_bytes());
        hasher.update(b"\n");
        hasher.update(signature.as_bytes());
        crate::hex::encode(&hasher.finalize())
    }

    fn sign_claims(claims: &PrincipalAssertion) -> AssertionEnvelope {
        let signature = root_key().sign(claims.canonical_message().as_bytes());
        AssertionEnvelope {
            assertion: claims.clone(),
            signature: crate::hex::encode(&signature.to_bytes()),
        }
    }

    /// One holder proof over `claims`, correctly bound and signed by `key`.
    fn proof_for(
        claims: &PrincipalAssertion,
        envelope: &AssertionEnvelope,
        target: &str,
        issued_at_ms: u64,
        key: &SigningKey,
    ) -> ProofEnvelope {
        let proof = HolderProof {
            v: PROOF_VERSION,
            assertion_hash: assertion_hash_of(claims, &envelope.signature),
            nonce: "bb".repeat(16),
            issued_at_ms,
            target: target.to_owned(),
            request_hash: "cc".repeat(32),
        };
        let signature = key.sign(proof.canonical_message().as_bytes());
        ProofEnvelope {
            proof,
            signature: crate::hex::encode(&signature.to_bytes()),
        }
    }

    fn route_body(
        service: &str,
        named: Option<&str>,
        envelope: &AssertionEnvelope,
        proof: &ProofEnvelope,
    ) -> Value {
        json!({
            "schema": "entry.route.v1",
            "service": service,
            "target": named,
            "assertion": envelope.to_value(),
            "proof": proof.to_value(),
        })
    }

    /// The fully valid ask: `terminal.read`, bound to `target`, holder-fresh at `NOW`.
    fn valid_route_body(app: &AppState, named: Option<&str>, proof_target: &str) -> Value {
        let claims = base_claims(app);
        let envelope = sign_claims(&claims);
        let proof = proof_for(&claims, &envelope, proof_target, NOW, &holder_key());
        route_body("terminal.read", named, &envelope, &proof)
    }

    fn flip_first_hex(text: &str) -> String {
        let mut chars = text.chars();
        let first = chars.next().expect("non-empty hex");
        let replacement = if first == 'a' { 'b' } else { 'a' };
        format!("{replacement}{}", chars.collect::<String>())
    }

    fn assert_route_refused(reply: &EntryReply, code: &str) {
        assert!(!reply.ok, "refused: {reply:?}");
        assert_eq!(reply.body["error"], json!(code), "{reply:?}");
        assert!(
            reply.body.get("route").is_none(),
            "no route on refusal: {reply:?}"
        );
    }

    fn assert_route_signed(reply: &EntryReply) -> RouteGrantEnvelope {
        assert!(reply.ok, "signed: {reply:?}");
        RouteGrantEnvelope::from_value(&reply.body["route"]).expect("a v1 route envelope")
    }

    /// The epoch subkey the subkey fixture configures (the seed its key file holds).
    fn subkey_key() -> SigningKey {
        SigningKey::from_bytes(&SUBKEY_SEED)
    }

    /// The certificate the subkey fixture writes: the root signs the 0x45 subkey for epoch 1.
    fn subkey_certificate() -> summrise_protocol::SubkeyCertificate {
        summrise_protocol::sign_subkey(&root_key(), 1, &subkey_key().verifying_key(), NOW)
    }

    /// The route-flag-on dispatch over `console`, with caller presented per call.
    fn route_handler(console: &Console, route_on: bool) -> EntryHandler {
        handler_with_route_flag(console.router(), console.app(), true, route_on)
    }

    /// Register one device in the workspace registry and bring its channel online serving
    /// `services`: the two facts resolution reads, through the channels test seam.
    async fn register_and_online(app: &AppState, seed: u8, services: &[&str]) -> String {
        let id = device_id_of(seed);
        app.devices
            .lock()
            .unwrap()
            .register(&id, &id, None, &[seed; 32], NOW)
            .expect("the device registers");
        app.channels
            .test_bring_online(&app.workspace_id(), &id, services)
            .await;
        id
    }

    /// A broker holding one fresh candidate for the 0x44 target, at the test clock.
    async fn broker_url_with_target_candidate() -> String {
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
            NOW,
        );
        summrise_mesh::Rendezvous::with_clock(peer, vec![candidate], 30_000, move || NOW)
            .register(&url)
            .await
            .expect("the target registers at the broker");
        url
    }

    /// A console whose 0x44 device is registered and online on both terminal services.
    /// With `with_candidate`, the broker view also names a way to dial it (signable); without,
    /// every gate before the candidate lookup still runs (refusal tests).
    async fn route_online(with_candidate: bool) -> (Console, TempDir, String) {
        let (console, dir) = if with_candidate {
            let url = broker_url_with_target_candidate().await;
            console_with_broker(&url)
        } else {
            console()
        };
        let target =
            register_and_online(&console.app(), 0x44, &["terminal.read", "terminal.create"]).await;
        (console, dir, target)
    }

    /// [`route_online(true)`] with the epoch subkey configured: the route arm mints with it.
    async fn route_online_with_subkey() -> (Console, TempDir, String) {
        let url = broker_url_with_target_candidate().await;
        let (console, dir) = console_with_subkey_and_broker(&url);
        let target =
            register_and_online(&console.app(), 0x44, &["terminal.read", "terminal.create"]).await;
        (console, dir, target)
    }

    #[tokio::test]
    async fn route_grant_flag_off_refuses_before_any_parsing() {
        let (console, _dir) = console();
        let app = console.app();
        let target = device_id_of(0x44);
        let body = valid_route_body(&app, Some(&target), &format!("mcp:{target}"));
        let reply =
            route_handler(&console, false)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "entry_not_enabled");
    }

    #[tokio::test]
    async fn route_grant_named_target_signs_route_for_the_channel_caller() {
        let (console, _dir, target) = route_online(true).await;
        let app = console.app();
        let handler = route_handler(&console, true);
        let body = valid_route_body(&app, Some(&target), &format!("mcp:{target}"));
        let reply = handler(
            caller_id(),
            EntryCall::new(ENTRY_OP_ROUTE_GRANT, body.clone()),
        )
        .await;
        let route = assert_route_signed(&reply);
        assert!(
            reply.body.get("subkey").is_none(),
            "no subkey configured: the reply is exactly the route, no sibling: {reply:?}"
        );
        let grant = &route.route_grant;
        // The caller is the channel's device id and nothing the body claimed.
        assert_eq!(grant.caller, caller_id());
        assert_eq!(grant.target, target);
        assert_eq!(grant.workspace, app.workspace_id().as_hex());
        assert_eq!(grant.grant_epoch, 1);
        assert_eq!(grant.service.name.as_str(), "terminal.read");
        assert_eq!(grant.candidates.len(), 1, "{route:?}");
        assert_eq!(grant.candidates[0].addr, "127.0.0.1:51820");
        // TTL O1: the peer selection value exactly, not merely a range.
        assert_eq!(grant.expires_at_ms - grant.issued_at_ms, 30_000);
        // Signed by the console root every device pins.
        let signature = crate::hex::decode_64(&route.signature).expect("signature hex");
        root_key()
            .verifying_key()
            .verify_strict(
                route.canonical_message().as_bytes(),
                &ed25519_dalek::Signature::from_bytes(&signature),
            )
            .expect("the console grant key signed the route");
        // The same body over another channel carries that channel's caller.
        let other_caller = device_id_of(0x66);
        let reply = handler(
            other_caller.clone(),
            EntryCall::new(ENTRY_OP_ROUTE_GRANT, body),
        )
        .await;
        assert_eq!(assert_route_signed(&reply).route_grant.caller, other_caller);
    }

    #[tokio::test]
    async fn route_grant_with_a_configured_subkey_signs_and_emits_the_certificate() {
        let (console, _dir, target) = route_online_with_subkey().await;
        let app = console.app();
        let body = valid_route_body(&app, Some(&target), &format!("mcp:{target}"));
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        let route = assert_route_signed(&reply);
        let certificate = summrise_protocol::SubkeyCertificate::from_value(&reply.body["subkey"])
            .expect("the certificate sibling is a wire certificate");
        assert_eq!(
            certificate,
            subkey_certificate(),
            "the configured certificate rides beside the envelope"
        );
        // The signature is the subkey's, not the root's: the device chain-checks it against the
        // certificate it was just handed.
        let signature = crate::hex::decode_64(&route.signature).expect("signature hex");
        subkey_key()
            .verifying_key()
            .verify_strict(
                route.canonical_message().as_bytes(),
                &ed25519_dalek::Signature::from_bytes(&signature),
            )
            .expect("the configured subkey signed the route");
        assert!(
            root_key()
                .verifying_key()
                .verify_strict(
                    route.canonical_message().as_bytes(),
                    &ed25519_dalek::Signature::from_bytes(&signature),
                )
                .is_err(),
            "a subkey mint never carries the root's signature"
        );
    }

    #[tokio::test]
    async fn route_grant_refuses_unavailable_when_the_configured_subkey_does_not_chain() {
        let (console, _dir, target) = route_online_with_subkey().await;
        let app = console.app();
        // A workspace epoch bump in force before its renewal lands the epoch-2 certificate: the
        // assertion (and the route) name the new epoch, the configured certificate names epoch 1,
        // so the mint refuses closed - never a root-signed fallback route.
        let mut claims = base_claims(&app);
        claims.grant_epoch = 2;
        let envelope = sign_claims(&claims);
        let proof = proof_for(
            &claims,
            &envelope,
            &format!("mcp:{target}"),
            NOW,
            &holder_key(),
        );
        let body = route_body("terminal.read", Some(&target), &envelope, &proof);
        app.workspace.lock().unwrap().grant_epoch = 2;

        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "unavailable");
    }

    #[tokio::test]
    async fn route_grant_null_target_resolves_the_one_online_holder() {
        let (console, _dir, target) = route_online(true).await;
        let app = console.app();
        let body = valid_route_body(&app, None, &format!("mcp:{target}"));
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_eq!(assert_route_signed(&reply).route_grant.target, target);
    }

    #[tokio::test]
    async fn route_grant_signs_service_inside_the_assertion_services() {
        let (console, _dir, _target) = route_online(true).await;
        let app = console.app();
        let target = device_id_of(0x44);
        let claims = base_claims(&app);
        let envelope = sign_claims(&claims);
        let proof = proof_for(
            &claims,
            &envelope,
            &format!("mcp:{target}"),
            NOW,
            &holder_key(),
        );
        let body = route_body("terminal.create", Some(&target), &envelope, &proof);
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        let route = assert_route_signed(&reply);
        assert_eq!(route.route_grant.service.name.as_str(), "terminal.create");
    }

    #[tokio::test]
    async fn route_grant_rejects_service_outside_the_assertion_services() {
        let (console, _dir, target) = route_online(false).await;
        let app = console.app();
        let mut claims = base_claims(&app);
        claims.services = Some(vec![svc("files.read")]);
        let envelope = sign_claims(&claims);
        let proof = proof_for(
            &claims,
            &envelope,
            &format!("mcp:{target}"),
            NOW,
            &holder_key(),
        );
        let body = route_body("terminal.create", Some(&target), &envelope, &proof);
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "service_denied");
    }

    #[tokio::test]
    async fn route_grant_rejects_when_the_assertion_narrows_to_no_services() {
        let (console, _dir, target) = route_online(false).await;
        let app = console.app();
        let mut claims = base_claims(&app);
        claims.services = None;
        let envelope = sign_claims(&claims);
        let proof = proof_for(
            &claims,
            &envelope,
            &format!("mcp:{target}"),
            NOW,
            &holder_key(),
        );
        let body = route_body("terminal.read", Some(&target), &envelope, &proof);
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "service_denied");
    }

    #[tokio::test]
    async fn route_grant_rejects_a_flipped_assertion_signature() {
        let (console, _dir) = console();
        let app = console.app();
        let claims = base_claims(&app);
        let mut envelope = sign_claims(&claims);
        envelope.signature = flip_first_hex(&envelope.signature);
        let proof = proof_for(
            &claims,
            &envelope,
            &format!("mcp:{}", device_id_of(0x44)),
            NOW,
            &holder_key(),
        );
        let body = route_body(
            "terminal.read",
            Some(&device_id_of(0x44)),
            &envelope,
            &proof,
        );
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "bad_assertion");
    }

    #[tokio::test]
    async fn route_grant_rejects_synthetic_fixture_signatures() {
        let (console, _dir) = console();
        let app = console.app();
        let claims = base_claims(&app);
        let mut envelope = sign_claims(&claims);
        envelope.signature = "ef".repeat(64);
        let mut proof = proof_for(
            &claims,
            &envelope,
            &format!("mcp:{}", device_id_of(0x44)),
            NOW,
            &holder_key(),
        );
        proof.signature = "ef".repeat(64);
        let body = route_body(
            "terminal.read",
            Some(&device_id_of(0x44)),
            &envelope,
            &proof,
        );
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "bad_assertion");
    }

    #[tokio::test]
    async fn route_grant_rejects_a_flipped_proof_signature() {
        let (console, _dir) = console();
        let app = console.app();
        let claims = base_claims(&app);
        let envelope = sign_claims(&claims);
        let mut proof = proof_for(
            &claims,
            &envelope,
            &format!("mcp:{}", device_id_of(0x44)),
            NOW,
            &holder_key(),
        );
        proof.signature = flip_first_hex(&proof.signature);
        let body = route_body(
            "terminal.read",
            Some(&device_id_of(0x44)),
            &envelope,
            &proof,
        );
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "bad_proof");
    }

    #[tokio::test]
    async fn route_grant_rejects_assertion_hash_mismatch_with_valid_holder_signature() {
        let (console, _dir) = console();
        let app = console.app();
        let claims = base_claims(&app);
        let envelope = sign_claims(&claims);
        // Holder signs a proof whose hash names a *different* assertion: signature valid,
        // binding wrong. Only the hash comparison kills it.
        let mut other = claims.clone();
        other.nonce = "dd".repeat(16);
        let other_envelope = sign_claims(&other);
        let mut proof = proof_for(
            &other,
            &other_envelope,
            &format!("mcp:{}", device_id_of(0x44)),
            NOW,
            &holder_key(),
        );
        proof.proof.assertion_hash = assertion_hash_of(&other, &other_envelope.signature);
        let body = route_body(
            "terminal.read",
            Some(&device_id_of(0x44)),
            &envelope,
            &proof,
        );
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "bad_proof");
    }

    #[tokio::test]
    async fn route_grant_rejects_same_holder_other_assertion_proof() {
        let (console, _dir) = console();
        let app = console.app();
        let claims = base_claims(&app);
        let envelope = sign_claims(&claims);
        // A complete, valid proof for another assertion of the same holder, transplanted.
        let mut other = claims.clone();
        other.nonce = "dd".repeat(16);
        let other_envelope = sign_claims(&other);
        let proof = proof_for(
            &other,
            &other_envelope,
            &format!("mcp:{}", device_id_of(0x44)),
            NOW,
            &holder_key(),
        );
        let body = route_body(
            "terminal.read",
            Some(&device_id_of(0x44)),
            &envelope,
            &proof,
        );
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "bad_proof");
    }

    #[tokio::test]
    async fn route_grant_rejects_proof_signed_by_another_key() {
        let (console, _dir) = console();
        let app = console.app();
        let claims = base_claims(&app);
        let envelope = sign_claims(&claims);
        let wrong_key = SigningKey::from_bytes(&[0x77; 32]);
        let proof = proof_for(
            &claims,
            &envelope,
            &format!("mcp:{}", device_id_of(0x44)),
            NOW,
            &wrong_key,
        );
        let body = route_body(
            "terminal.read",
            Some(&device_id_of(0x44)),
            &envelope,
            &proof,
        );
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "bad_proof");
    }

    #[tokio::test]
    async fn route_grant_rejects_a_stale_proof() {
        let (console, _dir) = console();
        let app = console.app();
        let claims = base_claims(&app);
        let envelope = sign_claims(&claims);
        let proof = proof_for(
            &claims,
            &envelope,
            &format!("mcp:{}", device_id_of(0x44)),
            NOW - 600_000,
            &holder_key(),
        );
        let body = route_body(
            "terminal.read",
            Some(&device_id_of(0x44)),
            &envelope,
            &proof,
        );
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "bad_proof");
    }

    #[tokio::test]
    async fn route_grant_rejects_workspace_mismatch() {
        let (console, _dir) = console();
        let app = console.app();
        let mut claims = base_claims(&app);
        claims.workspace = "99".repeat(16);
        let envelope = sign_claims(&claims);
        let proof = proof_for(
            &claims,
            &envelope,
            &format!("mcp:{}", device_id_of(0x44)),
            NOW,
            &holder_key(),
        );
        let body = route_body(
            "terminal.read",
            Some(&device_id_of(0x44)),
            &envelope,
            &proof,
        );
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "workspace_mismatch");
    }

    #[tokio::test]
    async fn route_grant_rejects_an_expired_assertion() {
        let (console, _dir) = console();
        let app = console.app();
        let mut claims = base_claims(&app);
        claims.issued_at_ms = NOW - 3_600_000;
        claims.expires_at_ms = NOW - 600_000;
        let envelope = sign_claims(&claims);
        let proof = proof_for(
            &claims,
            &envelope,
            &format!("mcp:{}", device_id_of(0x44)),
            NOW,
            &holder_key(),
        );
        let body = route_body(
            "terminal.read",
            Some(&device_id_of(0x44)),
            &envelope,
            &proof,
        );
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "expired");
    }

    #[tokio::test]
    async fn route_grant_rejects_a_not_yet_valid_assertion() {
        let (console, _dir) = console();
        let app = console.app();
        let mut claims = base_claims(&app);
        claims.issued_at_ms = NOW + 360_000;
        claims.expires_at_ms = NOW + 360_000 + 3_600_000;
        let envelope = sign_claims(&claims);
        let proof = proof_for(
            &claims,
            &envelope,
            &format!("mcp:{}", device_id_of(0x44)),
            NOW,
            &holder_key(),
        );
        let body = route_body(
            "terminal.read",
            Some(&device_id_of(0x44)),
            &envelope,
            &proof,
        );
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "not_yet_valid");
    }

    #[tokio::test]
    async fn route_grant_rejects_stale_and_future_grant_epochs() {
        let (console, _dir) = console();
        let app = console.app();
        app.workspace.lock().unwrap().grant_epoch = 2;
        for epoch in [1u64, 3u64] {
            let mut claims = base_claims(&app);
            claims.grant_epoch = epoch;
            let envelope = sign_claims(&claims);
            let proof = proof_for(
                &claims,
                &envelope,
                &format!("mcp:{}", device_id_of(0x44)),
                NOW,
                &holder_key(),
            );
            let body = route_body(
                "terminal.read",
                Some(&device_id_of(0x44)),
                &envelope,
                &proof,
            );
            let reply = route_handler(&console, true)(
                caller_id(),
                EntryCall::new(ENTRY_OP_ROUTE_GRANT, body),
            )
            .await;
            assert_route_refused(&reply, "bad_assertion");
        }
    }

    #[tokio::test]
    async fn route_grant_null_target_ambiguous_holders_signs_nothing() {
        let (console, _dir, target) = route_online(false).await;
        let app = console.app();
        register_and_online(&app, 0x45, &["terminal.read"]).await;
        let body = valid_route_body(&app, None, &format!("mcp:{target}"));
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "not_resolved");
    }

    #[tokio::test]
    async fn route_grant_null_target_policy_denied_signs_nothing() {
        let (console, _dir, target) = route_online(false).await;
        let app = console.app();
        app.workspace.lock().unwrap().policy = Some(crate::workspace::WorkspacePolicy::Strict);
        let body = valid_route_body(&app, None, &format!("mcp:{target}"));
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "not_resolved");
    }

    #[tokio::test]
    async fn route_grant_named_target_policy_denied_signs_nothing() {
        let (console, _dir, target) = route_online(false).await;
        let app = console.app();
        app.workspace.lock().unwrap().policy = Some(crate::workspace::WorkspacePolicy::Strict);
        let body = valid_route_body(&app, Some(&target), &format!("mcp:{target}"));
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "not_resolved");
    }

    #[tokio::test]
    async fn route_grant_named_target_not_a_holder_is_not_resolved() {
        let (console, _dir, _target) = route_online(false).await;
        let app = console.app();
        let named = device_id_of(0x46);
        let body = valid_route_body(&app, Some(&named), &format!("mcp:{named}"));
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "not_resolved");
    }

    #[tokio::test]
    async fn route_grant_named_target_with_second_holder_signs_the_named_one() {
        let (console, _dir, target) = route_online(true).await;
        let app = console.app();
        register_and_online(&app, 0x45, &["terminal.read"]).await;
        let body = valid_route_body(&app, Some(&target), &format!("mcp:{target}"));
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_eq!(assert_route_signed(&reply).route_grant.target, target);
    }

    #[tokio::test]
    async fn route_grant_null_target_rejects_proof_for_another_device() {
        let (console, _dir, _target) = route_online(false).await;
        let app = console.app();
        let other = device_id_of(0x46);
        let body = valid_route_body(&app, None, &format!("mcp:{other}"));
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "bad_proof");
    }

    #[tokio::test]
    async fn route_grant_named_proof_mismatch_is_malformed_through_the_handle() {
        let (console, _dir, target) = route_online(false).await;
        let app = console.app();
        let other = device_id_of(0x46);
        let body = valid_route_body(&app, Some(&target), &format!("mcp:{other}"));
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "malformed");
    }

    #[test]
    fn route_grant_check_proof_binding_rejects_a_mismatched_target_directly() {
        let target = device_id_of(0x44);
        assert_eq!(
            check_proof_binding(&format!("mcp:{}", device_id_of(0x46)), &target),
            Err("bad_proof")
        );
        assert_eq!(
            check_proof_binding(&format!("mcp:{target}"), &target),
            Ok(())
        );
    }

    #[tokio::test]
    async fn route_grant_rejects_an_other_device_audience() {
        let (console, _dir, target) = route_online(false).await;
        let app = console.app();
        let mut claims = base_claims(&app);
        claims.audience = Audience::Device(device_id_of(0x46));
        let envelope = sign_claims(&claims);
        let proof = proof_for(
            &claims,
            &envelope,
            &format!("mcp:{target}"),
            NOW,
            &holder_key(),
        );
        let body = route_body("terminal.read", Some(&target), &envelope, &proof);
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "bad_proof");
    }

    #[tokio::test]
    async fn route_grant_rejects_an_other_service_audience() {
        let (console, _dir, target) = route_online(false).await;
        let app = console.app();
        let mut claims = base_claims(&app);
        claims.audience = Audience::Service(svc("files.read"));
        claims.services = Some(vec![svc("files.read"), svc("terminal.read")]);
        let envelope = sign_claims(&claims);
        let proof = proof_for(
            &claims,
            &envelope,
            &format!("mcp:{target}"),
            NOW,
            &holder_key(),
        );
        let body = route_body("terminal.read", Some(&target), &envelope, &proof);
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "bad_proof");
    }

    #[tokio::test]
    async fn route_grant_workspace_audience_under_strict_policy_is_refused() {
        let (console, _dir, target) = route_online(false).await;
        let app = console.app();
        let mut claims = base_claims(&app);
        claims.policy = Policy::Strict;
        let envelope = sign_claims(&claims);
        let proof = proof_for(
            &claims,
            &envelope,
            &format!("mcp:{target}"),
            NOW,
            &holder_key(),
        );
        let body = route_body("terminal.read", Some(&target), &envelope, &proof);
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "bad_proof");
    }

    #[tokio::test]
    async fn route_grant_without_broker_candidates_is_not_resolved() {
        let (console, _dir, target) = route_online(false).await;
        let app = console.app();
        let body = valid_route_body(&app, Some(&target), &format!("mcp:{target}"));
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "not_resolved");
    }

    #[tokio::test]
    async fn route_grant_closed_body_extra_field_is_malformed() {
        let (console, _dir) = console();
        let app = console.app();
        let target = device_id_of(0x44);
        let mut body = valid_route_body(&app, Some(&target), &format!("mcp:{target}"));
        body.as_object_mut()
            .unwrap()
            .insert("ttl_ms".into(), json!(60_000));
        let reply =
            route_handler(&console, true)(caller_id(), EntryCall::new(ENTRY_OP_ROUTE_GRANT, body))
                .await;
        assert_route_refused(&reply, "malformed");
    }
}
