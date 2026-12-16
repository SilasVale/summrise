//! `POST /principal/assertion`: mint one portable principal assertion for the verified caller.
//!
//! Moved from the console's `http/wire.rs`. The route is always mounted at the hub entry (no
//! staging flag). The caller is the entry-verified principal extension — the route is never a
//! token door and never reads a session or cookie. A principal credential presented in
//! `x-summrise-principal-credential` is only a **holder-binding fact**: the hub has no second
//! pin to verify it and it grants no authority, so it must name the holder key this mint is for,
//! or the client would receive an assertion its proof can never satisfy. The assertion's role and
//! principal come from the verified extension: a member mints a member assertion for its own
//! principal id and can never mint as owner/admin.
//!
//! Destructive consent is derived from that same verified role, never from the request: an
//! operator or admin browser session's page assertion carries `allow_destructive: true` (the
//! page's terminal and workspace actions are the operator's own browser), while a member
//! assertion keeps it `false`. This is the page-assertion mint only: the entry's `/auth` cookie
//! assertion and every token and grant keep their own `allow_destructive` values.
//!
//! One `auth` audit row is appended per successful mint (`detail: "assertion"`, actor = the
//! verified role as the console wrote it); the mint's epoch subkey certificate rides the
//! `x-summrise-subkey` response header (never the body), with `Access-Control-Expose-Headers`,
//! and the holder key, assertion and signature are never audited or persisted.

use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::Json;
use summrise_protocol::{AssertionEnvelope, PrincipalCredential, SubkeyCertificate};

use crate::assertion::{Caller, MintRequest, SUBKEY_HEADER};
use crate::workspace::Role;

use super::super::error::ApiError;
use super::super::state::{ControlCaller, ControlState};
use super::deny;

/// The one request header a principal credential arrives in (the page's second, optional
/// authority; used here for holder binding only).
const PRINCIPAL_CREDENTIAL_HEADER: &str = "x-summrise-principal-credential";

/// The holder key a presented principal credential binds, or the closed refusal for a header
/// that is not exactly one well-formed credential. Never an authority: no assertion or proof is
/// verified here and nothing from it enters the audit.
fn holder_from_credential_header(headers: &HeaderMap) -> Result<Option<String>, ApiError> {
    let mut values = headers.get_all(PRINCIPAL_CREDENTIAL_HEADER).iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(ApiError::bad_request("multiple_authorities"));
    }
    let text = value
        .to_str()
        .ok()
        .filter(|text| text.len() <= summrise_protocol::MAX_CREDENTIAL_BYTES)
        .ok_or_else(|| ApiError::bad_request("malformed"))?;
    let body: serde_json::Value =
        serde_json::from_str(text).map_err(|_| ApiError::bad_request("malformed"))?;
    // The epoch subkey certificate may ride as an optional sibling member; validate its shape
    // when present, exactly like the console's reader, though nothing here trusts it.
    if let Some(subkey) = body.get("subkey") {
        SubkeyCertificate::from_value(subkey).map_err(|_| ApiError::bad_request("malformed"))?;
    }
    let credential =
        PrincipalCredential::from_value(&body).map_err(|_| ApiError::bad_request("malformed"))?;
    Ok(Some(credential.assertion.assertion.holder))
}

/// `POST /principal/assertion`: one subkey-signed assertion for the verified caller.
pub async fn mint_assertion(
    State(state): State<ControlState>,
    caller: ControlCaller,
    headers: HeaderMap,
    Json(request): Json<MintRequest>,
) -> Result<(HeaderMap, Json<AssertionEnvelope>), ApiError> {
    // A credential the page carried is only a holder-binding fact: the hub has no pin to verify
    // it, so it never grants authority here. It must name the key this mint is for, or the client
    // would receive an assertion its proof can never satisfy.
    let bound_holder = match holder_from_credential_header(&headers) {
        Ok(holder) => holder,
        Err(error) => return Err(deny(&state, None, error).await),
    };
    if let Some(holder) = bound_holder {
        if holder != request.holder {
            return Err(deny(&state, None, ApiError::bad_request("holder_mismatch")).await);
        }
    }

    // The caller is the verified extension: its principal and role, never anything from the
    // request. The minted assertion may not outlive the credential that asked for it.
    let verified = caller.verified().clone();
    // An operator or admin browser session is the operator's own page: its page assertion
    // carries destructive consent for the page's terminal and workspace tools. A member only
    // sees the console and never gets it. The flag is role-derived and never request-supplied.
    let allow_destructive = caller.role() >= Role::Operator;
    let assertion_caller = Caller {
        principal: caller.principal(),
        services: None,
        allow_destructive,
        device_scope: None,
        credential_expires_at_ms: Some(verified.expires_at_ms),
    };
    let now = state.now_ms();
    let minted = match state
        .role()
        .mint_assertion(&assertion_caller, &request, now)
    {
        Ok(minted) => minted,
        Err(refusal) => {
            let error = if refusal.is_forbidden() {
                ApiError::forbidden(refusal.code())
            } else {
                ApiError::bad_request(refusal.code())
            };
            return Err(deny(&state, None, error).await);
        }
    };

    // One `auth` row names the mint by its detail and the verified role label — never the
    // principal id, the holder key or the assertion, which is not persisted anywhere.
    state
        .audit()
        .append(&crate::audit::Entry {
            ts_ms: now,
            kind: "auth",
            device_id: None,
            status: StatusCode::OK.as_u16(),
            detail: Some("assertion"),
            tool: None,
            token_id: None,
            caller: None,
            trace: None,
            txn: None,
            machine_seq: None,
            actor: Some(caller.role().as_str()),
        })
        .await;

    // The epoch subkey certificate rides a response header, never the body: the envelope stays
    // the one wire shape it always was. The header is public material (epoch, subkey public key,
    // issue time, root signature) — the subkey's seed never leaves its private file.
    let mut response_headers = HeaderMap::new();
    if let Some(subkey) = &minted.subkey {
        response_headers.insert(
            SUBKEY_HEADER,
            HeaderValue::from_str(&serde_json::to_string(subkey).unwrap_or_default())
                .expect("the certificate JSON is ASCII with no control bytes"),
        );
        // Only the response that carries the header needs to expose it to a cross-origin reader;
        // the page is same-origin (where every header is readable) and a deployment that serves
        // the page from another origin adds CORS in front — this makes the certificate readable
        // there rather than silently filtered by the browser.
        response_headers.insert(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            HeaderValue::from_static(SUBKEY_HEADER),
        );
    }
    Ok((response_headers, Json(minted.envelope)))
}
