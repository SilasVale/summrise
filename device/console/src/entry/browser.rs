//! The browser-auth half of the entry door (C3-3 bootstrap): `auth.exchange` and
//! `auth.refresh`.
//!
//! `exchange` redeems the operator's credential through the router's own `/auth` handler
//! and signs one assertion for the holder; `refresh` rotates the console session - the
//! refresh token is the session token, so revoking it ends the session - and signs a
//! fresh assertion, or revokes it. The mint and the session helpers the two operations
//! share live here; the dispatch in [`super`] routes the calls, and the stream and http
//! halves stay beside it.

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};
use summrise_protocol::EntryReply;
use tower::ServiceExt as _;

use crate::assertion::{self, Caller, MintRequest};
use crate::http::AppState;
use crate::workspace::{Principal, PrincipalId, Role as ConsoleRole};
use crate::{auth, hex};

use super::{verify_assertion, EntryPrincipal};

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
pub(super) async fn exchange(router: &Router, app: &AppState, body: &Value) -> EntryReply {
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
pub(super) async fn refresh(router: &Router, app: &AppState, body: &Value) -> EntryReply {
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::{json, Value};
    use summrise_protocol::{EntryCall, EntryReply, ENTRY_OP_EXCHANGE, ENTRY_OP_REFRESH};

    use crate::workspace::{PrincipalId, Role as ConsoleRole};

    use super::super::handler;
    use super::super::tests::{caller_id, console, exchange_body, holder, NOW};
    use super::super::verify_assertion;

    #[tokio::test]
    async fn an_entry_exchange_signs_one_assertion_for_the_holder() {
        let (console, _dir) = console();
        let holder = holder();
        let handler = handler(console.router(), console.app(), true);
        let reply = handler(
            caller_id(),
            EntryCall::new(ENTRY_OP_EXCHANGE, exchange_body(&holder, &"11".repeat(32))),
        )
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
        let reply = handler(
            caller_id(),
            EntryCall::new(ENTRY_OP_EXCHANGE, exchange_body(&holder(), "x")),
        )
        .await;
        assert_eq!(reply, EntryReply::refused("entry_not_enabled"));
    }

    #[tokio::test]
    async fn an_unknown_entry_op_is_refused_before_its_body_is_read() {
        let (console, _dir) = console();
        let handler = handler(console.router(), console.app(), true);
        let mut call = EntryCall::new(ENTRY_OP_EXCHANGE, json!({}));
        call.op = "auth.logout".to_owned();
        assert_eq!(
            handler(caller_id(), call).await,
            EntryReply::refused("unknown_op")
        );
    }

    #[tokio::test]
    async fn a_bad_credential_is_refused_and_signs_nothing() {
        let (console, _dir) = console();
        let handler = handler(console.router(), console.app(), true);
        let reply = handler(
            caller_id(),
            EntryCall::new(
                ENTRY_OP_EXCHANGE,
                exchange_body(&holder(), &"33".repeat(32)),
            ),
        )
        .await;
        assert_eq!(reply, EntryReply::refused("bad_credential"));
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
        let reply = handler(
            caller_id(),
            EntryCall::new(
                ENTRY_OP_REFRESH,
                json!({
                    "holder": holder(),
                    "refresh": crate::hex::encode(&token),
                    "revoke": false,
                }),
            ),
        )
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
        let signed_in = handler(
            caller_id(),
            EntryCall::new(ENTRY_OP_EXCHANGE, exchange_body(&holder, &"11".repeat(32))),
        )
        .await;
        assert!(signed_in.ok);
        let refresh = signed_in.body["refresh"].as_str().unwrap().to_owned();
        let rotated = handler(
            caller_id(),
            EntryCall::new(
                ENTRY_OP_REFRESH,
                json!({ "holder": holder, "refresh": refresh, "revoke": false }),
            ),
        )
        .await;
        assert!(rotated.ok, "a live refresh rotates: {rotated:?}");
        assert_ne!(rotated.body["refresh"], refresh, "one-time rotation");
        let revoked = handler(
            caller_id(),
            EntryCall::new(
                ENTRY_OP_REFRESH,
                json!({ "holder": holder, "refresh": rotated.body["refresh"], "revoke": true }),
            ),
        )
        .await;
        assert_eq!(revoked, EntryReply::ok(json!({ "revoked": true })));
        let after = handler(
            caller_id(),
            EntryCall::new(
                ENTRY_OP_REFRESH,
                json!({ "holder": holder, "refresh": rotated.body["refresh"], "revoke": false }),
            ),
        )
        .await;
        assert_eq!(after, EntryReply::refused("bad_refresh"));
    }
}
