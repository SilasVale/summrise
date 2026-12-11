//! The control plane's half of the entry door's bootstrap calls (C3-3).
//!
//! The entry device cannot mint an assertion - only this console holds the workspace root key -
//! so the two bootstrap moments arrive here as [`EntryCall`] frames on the device's own channel:
//! `auth.exchange` (a typed token or login code becomes an assertion and a refresh token) and
//! `auth.refresh` (a refresh token becomes a fresh assertion, or is revoked). The exchange and
//! revoke are answered by running the console's *existing* `/auth` and `/logout` handlers through
//! the router with [`tower::ServiceExt::oneshot`], so the entry meets exactly the handlers,
//! extractors and layers a direct request would - never a parallel copy of them.
//!
//! **The assertion is the only thing that leaves.** The reply carries the signed assertion and a
//! refresh token; the console session token is the refresh token, so revoking it on sign-out is
//! the same `end_session` a browser logout runs. A refusal is one closed code and nothing else.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use axum::Router;
use ed25519_dalek::Signature;
use serde_json::{json, Value};
use summrise_protocol::principal::{AssertionEnvelope, Role};
use summrise_protocol::{
    EntryCall, EntryCallError, EntryReply, ENTRY_OP_EXCHANGE, ENTRY_OP_REFRESH,
};
use tower::ServiceExt as _;

use crate::assertion::{self, Caller, MintRequest};
use crate::http::AppState;
use crate::workspace::{Principal, PrincipalId, Role as ConsoleRole};
use crate::{auth, hex};

/// The future one entry call answers with.
pub(crate) type EntryFuture = Pin<Box<dyn Future<Output = EntryReply> + Send>>;

/// The dispatch the device channel calls: one entry call in, one bounded reply out.
pub(crate) type EntryHandler = Arc<dyn Fn(EntryCall) -> EntryFuture + Send + Sync>;

/// The identity an entry handler verified, inserted into the request it runs.
///
/// It is insertable only by this module - a header can never produce it - and it ranks below
/// Access and above an ordinary session in [`crate::http`]'s identity read.
#[derive(Clone, Debug)]
pub(crate) struct EntryPrincipal {
    /// The email the assertion named, when it named one.
    pub(crate) email: Option<String>,
    /// The workspace role the assertion claimed.
    pub(crate) role: ConsoleRole,
    /// The member it claimed to be.
    pub(crate) principal: PrincipalId,
}

/// The one dispatch for entry frames, capturing the router it runs handlers through.
pub(crate) fn handler(router: Router, app: AppState, enabled: bool) -> EntryHandler {
    Arc::new(move |call| {
        let router = router.clone();
        let app = Arc::clone(&app);
        Box::pin(async move { handle(router, app, enabled, call).await })
    })
}

/// Answer one entry call, or refuse it before any operation reads the body.
async fn handle(router: Router, app: AppState, enabled: bool, call: EntryCall) -> EntryReply {
    if !enabled {
        return EntryReply::refused("entry_not_enabled");
    }
    if let Err(error) = call.validate() {
        return EntryReply::refused(match error {
            EntryCallError::UnsupportedVersion => "unsupported_version",
            EntryCallError::UnknownOp => "unknown_op",
            EntryCallError::Malformed => "malformed",
        });
    }
    match call.op.as_str() {
        ENTRY_OP_EXCHANGE => exchange(&router, &app, &call.body).await,
        ENTRY_OP_REFRESH => refresh(&router, &app, &call.body).await,
        // `validate` closed the set; this arm is the compiler's exhaustive answer, not a policy.
        _ => EntryReply::refused("unknown_op"),
    }
}

/// What one oneshot request answered.
struct Answer {
    status: StatusCode,
    body: String,
}

/// Run one request through the real router with an entry identity in its extensions.
async fn run(
    router: &Router,
    method: Method,
    path: &str,
    entry: Option<EntryPrincipal>,
    bearer: Option<&str>,
    body: Option<Value>,
) -> Answer {
    let mut builder = Request::builder().method(method).uri(path);
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    if let Some(bearer) = bearer {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {bearer}"));
    }
    let text = body.map(|body| body.to_string()).unwrap_or_default();
    let mut request = builder.body(Body::from(text)).expect("a request");
    if let Some(entry) = entry {
        request.extensions_mut().insert(entry);
    }
    let response = match router.clone().oneshot(request).await {
        Ok(response) => response,
        Err(infallible) => match infallible {},
    };
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    Answer { status, body }
}

/// `auth.exchange`: redeem the operator's credential, then sign one assertion for the holder.
async fn exchange(router: &Router, app: &AppState, body: &Value) -> EntryReply {
    let Some(holder) = holder(body) else {
        return EntryReply::refused("malformed");
    };
    let Some(credential) = body.get("credential").and_then(Value::as_object) else {
        return EntryReply::refused("malformed");
    };
    if credential.len() != 1 {
        return EntryReply::refused("malformed");
    }
    let request = if let Some(token) = credential.get("token") {
        json!({ "token": token })
    } else if let Some(code) = credential.get("code") {
        json!({ "code": code })
    } else {
        return EntryReply::refused("malformed");
    };
    let answer = run(router, Method::POST, "/auth", None, None, Some(request)).await;
    if answer.status != StatusCode::OK {
        return EntryReply::refused("bad_credential");
    }
    let value: Value = serde_json::from_str(&answer.body).unwrap_or(Value::Null);
    let Some(refresh) = value.get("token").and_then(Value::as_str) else {
        return EntryReply::refused("bad_credential");
    };
    let expires_at_ms = value
        .get("expires_at_ms")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    // The session `/auth` just created names the identity to mint for; an exchange whose
    // session cannot be found signs nothing rather than falling back to any other identity.
    let Some((role, principal)) = identity_for_refresh(app, refresh) else {
        return EntryReply::refused("bad_credential");
    };
    mint(app, &holder, refresh, expires_at_ms, role, principal)
}

/// `auth.refresh`: rotate the console session and sign a fresh assertion, or revoke it.
async fn refresh(router: &Router, app: &AppState, body: &Value) -> EntryReply {
    let Some(holder) = holder(body) else {
        return EntryReply::refused("malformed");
    };
    let Some(presented) = body
        .get("refresh")
        .and_then(Value::as_str)
        .filter(|refresh| is_hex(refresh, 64))
    else {
        return EntryReply::refused("malformed");
    };
    let revoke = body.get("revoke").and_then(Value::as_bool).unwrap_or(false);
    let token = hex::decode_32(presented);
    let token_hash = token.map(|token| crate::http::hash_of(&token));
    let session = token_hash.and_then(|hash| {
        let now = (app.now)();
        app.sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .find(|session| {
                constant_time_eq(&hash, &session.token_hash) && now < session.expires_at_ms
            })
            .cloned()
    });
    let Some(session) = session else {
        return EntryReply::refused("bad_refresh");
    };
    if revoke {
        // An assertion, when the entry could still read one, names the operator being signed out:
        // it is verified here for the record and never trusted for the revocation itself (the
        // refresh hash is what ends the session).
        if let Some(text) = body.get("assertion").and_then(Value::as_str) {
            if let Err(code) = verify_assertion(app, text, (app.now)()) {
                return EntryReply::refused(code);
            }
        }
        // The console session is the refresh token: ending it here is the whole revocation.
        return match end_session(app, &session.token_hash) {
            Ok(()) => EntryReply::ok(json!({ "revoked": true })),
            Err(_) => EntryReply::refused("revoke_failed"),
        };
    }
    // One-time rotation: the new session replaces the old before the old is answered with.
    let (next, next_token) = new_session_for(app, &session).await;
    if let Err(error) = end_session(app, &session.token_hash) {
        eprintln!("summrise-console: the rotated entry session could not be ended: {error}");
    }
    let reply = mint(
        app,
        &holder,
        &hex::encode(&next_token),
        next.expires_at_ms,
        session.role,
        session.principal,
    );
    // The router's `/logout` half is unused on a rotation; keep the parameter honest.
    let _ = router;
    reply
}

/// The role and principal of the live session a refresh token names, if any.
fn identity_for_refresh(app: &AppState, refresh: &str) -> Option<(ConsoleRole, PrincipalId)> {
    let token = hex::decode_32(refresh)?;
    let hash = crate::http::hash_of(&token);
    let now = (app.now)();
    app.sessions
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .iter()
        .find(|session| constant_time_eq(&hash, &session.token_hash) && now < session.expires_at_ms)
        .map(|session| (session.role, session.principal))
}

/// Mint one assertion for `holder` from the session's facts.
fn mint(
    app: &AppState,
    holder: &str,
    refresh: &str,
    credential_expires_at_ms: u64,
    role: ConsoleRole,
    principal: PrincipalId,
) -> EntryReply {
    let workspace = app
        .workspace
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    let now = (app.now)();
    let caller = Caller {
        principal: Principal {
            workspace: workspace.id,
            role,
            principal,
        },
        services: None,
        allow_destructive: false,
        device_scope: None,
        credential_expires_at_ms: Some(credential_expires_at_ms),
    };
    let request = MintRequest {
        holder: holder.to_owned(),
        audience: "workspace".to_owned(),
        ttl_ms: None,
    };
    match assertion::mint(&app.grant_key, &caller, &request, &workspace, now) {
        Ok(minted) => {
            let assertion = serde_json::to_string(&minted.envelope.to_value()).unwrap_or_default();
            EntryReply::ok(json!({
                "assertion": assertion,
                "refresh": refresh,
                "expires_at_ms": minted.envelope.assertion.expires_at_ms,
                "principal_id": minted.envelope.assertion.principal,
                "workspace": minted.envelope.assertion.workspace,
                "role": minted.envelope.assertion.role.as_str(),
                "epoch": minted.envelope.assertion.grant_epoch,
            }))
        }
        Err(refusal) => EntryReply::refused(refusal.code()),
    }
}

/// One new console session with the same facts as `old`.
async fn new_session_for(app: &AppState, old: &auth::Session) -> (auth::Session, [u8; 32]) {
    let workspace = app
        .workspace
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .id;
    crate::http::new_session(app, "entry", &workspace, old.role, old.principal).await
}

/// End one console session by token hash, persisting the removal first.
fn end_session(app: &AppState, token_hash: &[u8; 32]) -> Result<(), String> {
    crate::http::end_session(app, token_hash)
}

/// The holder key the assertion is signed for: 64 lowercase hex.
fn holder(body: &Value) -> Option<String> {
    body.get("holder")
        .and_then(Value::as_str)
        .filter(|holder| is_hex(holder, 64))
        .map(str::to_owned)
}

fn is_hex(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

fn constant_time_eq(left: &[u8; 32], right: &[u8; 32]) -> bool {
    left.iter()
        .zip(right)
        .fold(0u8, |diff, (a, b)| diff | (a ^ b))
        == 0
}

/// Verify one assertion envelope against this console's own workspace root key.
///
/// The holder proof is not checked here: the entry already checked it offline before forwarding,
/// and this is an identity mapping for the handler that runs next, not an authorization decision.
/// The root signature, the workspace and the validity window are.
pub(crate) fn verify_assertion(
    app: &AppState,
    text: &str,
    now_ms: u64,
) -> Result<EntryPrincipal, &'static str> {
    if text.len() > 4096 {
        return Err("malformed");
    }
    let value: Value = serde_json::from_str(text).map_err(|_| "malformed")?;
    let envelope = AssertionEnvelope::from_value(&value).map_err(|_| "malformed")?;
    let signature = hex::decode_64(&envelope.signature).ok_or("malformed")?;
    app.grant_key
        .verifying_key()
        .verify_strict(
            envelope.canonical_message().as_bytes(),
            &Signature::from_bytes(&signature),
        )
        .map_err(|_| "bad_assertion")?;
    let workspace = app
        .workspace
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .id
        .as_hex();
    if envelope.assertion.workspace != workspace {
        return Err("workspace_mismatch");
    }
    let skew = summrise_core::grant::CLOCK_SKEW_MS as u64;
    if now_ms.saturating_add(skew) < envelope.assertion.issued_at_ms {
        return Err("not_yet_valid");
    }
    if now_ms.saturating_sub(skew) >= envelope.assertion.expires_at_ms {
        return Err("expired");
    }
    let role = match envelope.assertion.role {
        Role::Member => ConsoleRole::Member,
        Role::Operator => ConsoleRole::Operator,
        Role::Admin => ConsoleRole::Admin,
    };
    let principal = PrincipalId::from_hex(&envelope.assertion.principal).ok_or("malformed")?;
    Ok(EntryPrincipal {
        email: None,
        role,
        principal,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, OpsPolicy};
    use crate::http::Console;

    const NOW: u64 = 1_700_000_000_000;

    /// A unique directory under the system temp directory, removed on drop.
    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "summrise-console-entry-{}-{}-{label}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("the test directory");
            Self(path)
        }

        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A real console over a fresh data directory, with the entry listener on.
    fn console() -> (Console, TempDir) {
        let dir = TempDir::new("entry");
        let token = dir.path().join("operator.token");
        let key = dir.path().join("grant.key");
        std::fs::write(&token, "11".repeat(32)).unwrap();
        std::fs::write(&key, "22".repeat(32)).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for path in [&token, &key] {
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
            }
        }
        let config = Config {
            operator_token_file: token,
            grant_key_file: key,
            data: dir.path().to_path_buf(),
            bind: "127.0.0.1".parse().unwrap(),
            port: 0,
            access: None,
            trusted_proxy: None,
            ops_policy: OpsPolicy::default(),
            mesh_broker: None,
            mesh_broker_trust: summrise_mesh::BrokerTrust::default(),
            ops_frame_upstream: None,
            ops_device_token_file: None,
            ops_frame_device: None,
            version: "entry-test".to_owned(),
            entry_listener: true,
        };
        let console = Console::load_with_clock(&config, || NOW).expect("the console loads");
        // A fresh workspace has epoch 0 and an epoch-bearing assertion never does: the console
        // bumps it at install time. The test states the post-install fact directly.
        console.app().workspace.lock().unwrap().grant_epoch = 1;
        (console, dir)
    }

    /// A real Ed25519 point: an arbitrary hex string is not one, and the mint says so.
    fn holder() -> String {
        crate::hex::encode(
            ed25519_dalek::SigningKey::from_bytes(&[0x33; 32])
                .verifying_key()
                .as_bytes(),
        )
    }

    fn exchange_body(holder: &str, token: &str) -> Value {
        json!({ "holder": holder, "credential": { "token": token } })
    }

    #[tokio::test]
    async fn an_entry_exchange_signs_one_assertion_for_the_holder() {
        let (console, _dir) = console();
        let holder = holder();
        let handler = handler(console.router(), console.app(), true);
        let reply = handler(EntryCall::new(
            ENTRY_OP_EXCHANGE,
            exchange_body(&holder, &"11".repeat(32)),
        ))
        .await;
        assert!(reply.ok, "a valid operator token signs in: {reply:?}");
        let assertion: Value =
            serde_json::from_str(reply.body["assertion"].as_str().expect("assertion"))
                .expect("json");
        assert_eq!(assertion["assertion"]["holder"], holder);
        assert_eq!(
            assertion["assertion"]["workspace"],
            console.app().workspace_id().as_hex()
        );
        assert_eq!(reply.body["refresh"].as_str().map(str::len), Some(64));
        assert_eq!(
            reply.body["expires_at_ms"],
            assertion["assertion"]["expires_at_ms"]
        );
        // The assertion really verifies against this console's own root key.
        let principal = verify_assertion(
            &console.app(),
            reply.body["assertion"].as_str().unwrap(),
            NOW,
        )
        .expect("the console verifies what it signed");
        assert!(matches!(
            principal.role,
            ConsoleRole::Admin | ConsoleRole::Operator
        ));
    }

    #[tokio::test]
    async fn an_entry_call_is_refused_when_the_listener_is_off() {
        let (console, _dir) = console();
        let handler = handler(console.router(), console.app(), false);
        let reply = handler(EntryCall::new(
            ENTRY_OP_EXCHANGE,
            exchange_body(&holder(), "x"),
        ))
        .await;
        assert_eq!(reply, EntryReply::refused("entry_not_enabled"));
    }

    #[tokio::test]
    async fn an_unknown_entry_op_is_refused_before_its_body_is_read() {
        let (console, _dir) = console();
        let handler = handler(console.router(), console.app(), true);
        let mut call = EntryCall::new(ENTRY_OP_EXCHANGE, json!({}));
        call.op = "auth.logout".to_owned();
        assert_eq!(handler(call).await, EntryReply::refused("unknown_op"));
    }

    #[tokio::test]
    async fn a_bad_credential_is_refused_and_signs_nothing() {
        let (console, _dir) = console();
        let handler = handler(console.router(), console.app(), true);
        let reply = handler(EntryCall::new(
            ENTRY_OP_EXCHANGE,
            exchange_body(&holder(), &"33".repeat(32)),
        ))
        .await;
        assert_eq!(reply, EntryReply::refused("bad_credential"));
    }

    #[tokio::test]
    async fn the_entry_extension_is_believed_after_access_and_before_a_session() {
        let (console, _dir) = console();
        let app = console.app();
        let entry = EntryPrincipal {
            email: None,
            role: ConsoleRole::Operator,
            principal: PrincipalId::OWNER,
        };
        let headers = axum::http::HeaderMap::new();
        let (operator, _) = app.identity_from(&headers, None, Some(&entry));
        assert_eq!(operator.expect("the entry is an identity").via, "entry");
        // A header alone is not: the trusted-proxy list is empty, so x-forwarded-user means nothing.
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("x-forwarded-user", "someone".parse().unwrap());
        let (operator, _) = app.identity_from(&headers, None, None);
        assert!(operator.is_none(), "a header never makes an operator");
        // An entry identity outranks a session cookie (the brief's order: Access, entry, session).
        assert_eq!(
            app.identity_from(&headers, None, Some(&entry))
                .0
                .expect("the entry still wins")
                .via,
            "entry"
        );
    }

    /// A member's verified session mints a member assertion for that member - never an
    /// owner's. The role and principal in the assertion come from the session the refresh
    /// token named, so no session can be widened by passing through the entry.
    #[tokio::test]
    async fn a_member_session_mints_a_member_assertion_never_an_owner_one() {
        let (console, _dir) = console();
        let app = console.app();
        let handler = handler(console.router(), Arc::clone(&app), true);
        let member = PrincipalId::from_hex(&"cd".repeat(16)).expect("a principal id");
        let (_session, token) = crate::http::new_session(
            &app,
            "token",
            &app.workspace_id(),
            ConsoleRole::Member,
            member,
        )
        .await;
        let reply = handler(EntryCall::new(
            ENTRY_OP_REFRESH,
            json!({
                "holder": holder(),
                "refresh": crate::hex::encode(&token),
                "revoke": false,
            }),
        ))
        .await;
        assert!(reply.ok, "a live member refresh answers: {reply:?}");
        assert_eq!(reply.body["role"], "member");
        assert_eq!(reply.body["principal_id"], member.as_hex());
        assert_ne!(
            reply.body["principal_id"],
            PrincipalId::OWNER.as_hex(),
            "a member session must never mint an owner assertion"
        );
        let principal = verify_assertion(
            &app,
            reply.body["assertion"].as_str().expect("assertion"),
            NOW,
        )
        .expect("the console verifies what it signed");
        assert_eq!(principal.role, ConsoleRole::Member);
        assert_eq!(principal.principal, member);
    }

    /// The exchange is the only bootstrap: a session it created can be revoked by refresh.
    #[tokio::test]
    async fn a_refresh_rotates_the_console_session_and_a_revoke_ends_it() {
        let (console, _dir) = console();
        let app = console.app();
        let router = console.router();
        let handler = handler(router, Arc::clone(&app), true);
        let holder = holder();
        let signed_in = handler(EntryCall::new(
            ENTRY_OP_EXCHANGE,
            exchange_body(&holder, &"11".repeat(32)),
        ))
        .await;
        assert!(signed_in.ok);
        let refresh = signed_in.body["refresh"].as_str().unwrap().to_owned();
        let rotated = handler(EntryCall::new(
            ENTRY_OP_REFRESH,
            json!({ "holder": holder, "refresh": refresh, "revoke": false }),
        ))
        .await;
        assert!(rotated.ok, "a live refresh rotates: {rotated:?}");
        assert_ne!(rotated.body["refresh"], refresh, "one-time rotation");
        let revoked = handler(EntryCall::new(
            ENTRY_OP_REFRESH,
            json!({ "holder": holder, "refresh": rotated.body["refresh"], "revoke": true }),
        ))
        .await;
        assert_eq!(revoked, EntryReply::ok(json!({ "revoked": true })));
        let after = handler(EntryCall::new(
            ENTRY_OP_REFRESH,
            json!({ "holder": holder, "refresh": rotated.body["refresh"], "revoke": false }),
        ))
        .await;
        assert_eq!(after, EntryReply::refused("bad_refresh"));
    }

    // --- C3-4 S2 RED tests (cont-c34-s2) -------------------------------------
    // These pin only the contract the merged S1 wire format and the golden
    // fixture decide: dispatch through the real router under the verified
    // assertion, the `entry.reply.v1` reply shape, the closed refusal codes
    // `verify_assertion` already returns, and undecodable `body_b64`.
    // Open rulings (independent-reclassification table scope, the response
    // header allowlist, the single audit row's kind/actor, truncation cut
    // semantics) are recorded in round18/cont-971672ab/l2-c34s2-report.md
    // and intentionally have no test here yet.

    /// One inner `entry.request.v1` body, field-for-field as S1 validates it.
    fn http_body(assertion: &str, body_b64: Option<&str>) -> Value {
        json!({
            "schema": "entry.request.v1",
            "method": "GET",
            "route": "fleet.list",
            "path": "/fleet",
            "query": null,
            "headers": { "accept": "application/json" },
            "body_b64": body_b64,
            "assertion": assertion,
            "entry_device": "cd".repeat(32),
            "request_id": "0123456789abcdef0123456789abcdef",
        })
    }

    /// A real assertion minted the way the entry mints one: by exchange.
    async fn minted_assertion(handler: &EntryHandler) -> String {
        let reply = handler(EntryCall::new(
            ENTRY_OP_EXCHANGE,
            exchange_body(&holder(), &"11".repeat(32)),
        ))
        .await;
        assert!(reply.ok, "the exchange mints: {reply:?}");
        reply.body["assertion"]
            .as_str()
            .expect("an assertion")
            .to_owned()
    }

    #[tokio::test]
    async fn an_http_entry_request_is_dispatched_through_the_router_with_the_verified_assertion() {
        let (console, _dir) = console();
        let handler = handler(console.router(), console.app(), true);
        let assertion = minted_assertion(&handler).await;
        let reply = handler(EntryCall::new(
            summrise_protocol::ENTRY_OP_HTTP_REQUEST,
            http_body(&assertion, None),
        ))
        .await;
        assert!(
            reply.ok,
            "a valid http entry request is answered: {reply:?}"
        );
        assert_eq!(reply.body["schema"], "entry.reply.v1");
        assert_eq!(reply.body["status"], 200);
        assert_eq!(reply.body["truncated"], false);
        let content_type = reply.body["headers"]["content-type"]
            .as_str()
            .expect("the fixture reply carries content-type");
        assert!(
            content_type.contains("application/json"),
            "fleet.list answers JSON: {content_type}"
        );
        // An empty fleet answers `[]`, whose padded base64 is `W10=`.
        assert_eq!(reply.body["body_b64"], "W10=");
    }

    #[tokio::test]
    async fn an_http_entry_request_with_a_forged_assertion_is_refused_and_signs_nothing() {
        let (console, _dir) = console();
        let handler = handler(console.router(), console.app(), true);
        let assertion = minted_assertion(&handler).await;
        let mut forged: Value = serde_json::from_str(&assertion).expect("an envelope");
        let signature = forged["signature"]
            .as_str()
            .expect("a signature")
            .to_owned();
        let flipped = if signature.starts_with('0') {
            format!("1{}", &signature[1..])
        } else {
            format!("0{}", &signature[1..])
        };
        forged["signature"] = Value::String(flipped);
        let reply = handler(EntryCall::new(
            summrise_protocol::ENTRY_OP_HTTP_REQUEST,
            http_body(&forged.to_string(), None),
        ))
        .await;
        assert_eq!(reply, EntryReply::refused("bad_assertion"));
    }

    #[tokio::test]
    async fn an_http_entry_request_with_undecodable_body_b64_is_malformed() {
        let (console, _dir) = console();
        let handler = handler(console.router(), console.app(), true);
        let assertion = minted_assertion(&handler).await;
        let reply = handler(EntryCall::new(
            summrise_protocol::ENTRY_OP_HTTP_REQUEST,
            http_body(&assertion, Some("!!not-base64!!")),
        ))
        .await;
        assert_eq!(reply, EntryReply::refused("malformed"));
    }
}
