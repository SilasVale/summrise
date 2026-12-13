//! The operator identities every authenticated route extracts: who is asking
//! ([`Operator`]), the authenticated session ([`OperatorSession`]) and the C1 mint's
//! verified caller ([`MintCaller`]), plus the mint handler behind that caller.
//!
//! Split from `http.rs` as the contiguous extractor block: the identity types, the one label
//! derivation the audit uses, and the two `FromRequestParts` implementations that authenticate
//! before a handler's body is read. `mint_assertion` is `pub(super)` because the router in
//! `http/console.rs` mounts it.

use std::net::SocketAddr;

use axum::extract::{ConnectInfo, MatchedPath, State};
use axum::http::StatusCode;
use axum::Json;

use super::mcp_wire::{live_token, TokenRefusal};
use super::{ApiError, AppState};
use crate::assertion::{self, DeviceScope, MintRequest};
use crate::workspace::{Principal, PrincipalId, Role};
use summrise_protocol::AssertionEnvelope;

/// Who the console believes is asking: a session, or an Access identity.
pub(crate) struct Operator {
    /// The verified email, when Access answered.
    pub(super) email: Option<String>,
    /// `"access"`, `"entry"`, `"proxy"` or `"session"`, for the probe and the audit.
    pub(crate) via: &'static str,
    /// The role the verified identity acts with: the session's stored role, or admin for the
    /// edge/proxy identities that are the operator itself.
    pub(crate) role: Role,
    /// The member behind the identity: a session's stored principal, or the owner for an edge
    /// identity that is the operator itself.
    pub(crate) principal: PrincipalId,
}

impl Operator {
    /// A bounded, server-derived label for the audit: who acted, never what the caller claimed.
    ///
    /// It is built from the verified identity alone (`via` and, for Access or the trusted proxy,
    /// the identity that edge asserted), so no request header or body can choose it. The bound
    /// keeps an overlong email or login from growing the audit line without limit.
    pub(crate) fn label(&self) -> String {
        const MAX_CHARS: usize = 128;
        let label = match (self.via, self.email.as_deref()) {
            ("access", Some(email)) => format!("access:{email}"),
            ("proxy", Some(login)) => format!("proxy:{login}"),
            ("access", None) => "access".to_owned(),
            ("proxy", None) => "proxy".to_owned(),
            ("entry", _) => "entry".to_owned(),
            _ => "session".to_owned(),
        };
        label.chars().take(MAX_CHARS).collect()
    }
}

/// An operator session, as an extractor: every route that takes this argument is authenticated
/// before its body is read.
pub(crate) struct OperatorSession {
    /// The verified principal behind the credential: the workspace it belongs to and the role it
    /// acts with. Authentication happened in the extractor; a route that needs more asks this.
    pub(crate) principal: Principal,
}

#[axum::async_trait]
impl axum::extract::FromRequestParts<AppState> for OperatorSession {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        // The peer address is what makes a proxy's claim believable. Axum's connect-info service
        // inserts it; a request cannot carry it in its headers, which is the whole point.
        let peer = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|ConnectInfo(address)| address.ip());
        match state.operator_from(
            &parts.headers,
            peer,
            parts.extensions.get::<crate::entry::EntryPrincipal>(),
        ) {
            Some(operator) => Ok(OperatorSession {
                principal: Principal {
                    workspace: state.workspace_id(),
                    role: operator.role,
                    principal: operator.principal,
                },
            }),
            None => {
                let route = parts
                    .extensions
                    .get::<MatchedPath>()
                    .map(|matched| matched.as_str().to_owned());
                Err(state
                    .refuse_attributed(
                        &parts.headers,
                        route.as_deref().unwrap_or("unknown"),
                        peer,
                        None,
                        ApiError::unauthorized(),
                        "unauthorized",
                    )
                    .await)
            }
        }
    }
}

/// The verified caller of the C1 mint: a live session, or a permanent API token.
///
/// Dual-read, one credential. A session - the cookie or a bearer session token - is the principal
/// it names. An `srm_` bearer is its token record: its tool list is the assertion's `services`
/// ceiling, its role claim the role, and its device scope the most the assertion may address. The
/// two are never combined; one request presents one authority.
pub(crate) struct MintCaller {
    pub(super) caller: assertion::Caller,
    /// The credential the page presented, when it did; bound to the holder the mint names.
    pub(super) credential: Option<summrise_protocol::PrincipalCredential>,
}

#[axum::async_trait]
impl axum::extract::FromRequestParts<AppState> for MintCaller {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        // One authority member per request, read before the session fallback: a page cannot send
        // both a credential and a bearer record and ask two readers to choose between them.
        // The C1 credential on a page API request. The console parses the shape and binds it to
        // the mint; it never trusts its claims for authority - only the device pins the root key
        // and verifies the proof.
        let mut values = parts
            .headers
            .get_all(crate::mcp::PRINCIPAL_CREDENTIAL_HEADER)
            .iter();
        let presented = values.next();
        let credential = if let Some(value) = presented {
            if values.next().is_some() {
                return Err(state
                    .deny(None, ApiError::bad_request("multiple_authorities"))
                    .await);
            }
            let Some(text) = value
                .to_str()
                .ok()
                .filter(|text| text.len() <= summrise_protocol::MAX_CREDENTIAL_BYTES)
            else {
                return Err(state.deny(None, ApiError::bad_request("malformed")).await);
            };
            let Ok(body) = serde_json::from_str::<serde_json::Value>(text) else {
                return Err(state.deny(None, ApiError::bad_request("malformed")).await);
            };
            match summrise_protocol::PrincipalCredential::from_value(&body) {
                Ok(credential) => Some(credential),
                Err(_) => return Err(state.deny(None, ApiError::bad_request("malformed")).await),
            }
        } else {
            None
        };
        if let Some(token) = crate::mcp::bearer_value(&parts.headers) {
            if credential.is_some() {
                return Err(state
                    .deny(None, ApiError::bad_request("multiple_authorities"))
                    .await);
            }
            if token.starts_with(crate::tokens::TOKEN_PREFIX) {
                // The same one decision the MCP doors make about a token bearer: unknown,
                // expired, stale-epoch and member tokens are all refused here too.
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
                let services = match assertion::services_from_tools(&record.tools) {
                    Ok(services) => services,
                    Err(refusal) => {
                        return Err(state
                            .deny(None, ApiError::bad_request(refusal.code()))
                            .await)
                    }
                };
                let device_scope = match &record.device_ids {
                    Some(ids) => DeviceScope::Devices(ids.clone()),
                    None => DeviceScope::Device(record.device_id.clone()),
                };
                return Ok(MintCaller {
                    caller: assertion::Caller {
                        principal: Principal {
                            workspace: state.workspace_id(),
                            // A token row stores no principal id: it is a workspace-level
                            // capability, so it carries the owner id the edge identities use.
                            principal: PrincipalId::OWNER,
                            // A row from before roles carried no claim and kept today's power;
                            // the assertion gives it the narrowest role that may call a service,
                            // never an admin the record did not say.
                            role: record.role.unwrap_or(Role::Operator),
                        },
                        services: Some(services),
                        allow_destructive: record.allow_destructive,
                        device_scope: Some(device_scope),
                        credential_expires_at_ms: record.expires_at_ms,
                    },
                    credential,
                });
            }
        }
        if let Some(session) = state.session_from(&parts.headers) {
            return Ok(MintCaller {
                caller: assertion::Caller {
                    principal: Principal {
                        workspace: session.workspace,
                        role: session.role,
                        principal: session.principal,
                    },
                    services: None,
                    allow_destructive: false,
                    device_scope: None,
                    credential_expires_at_ms: Some(session.expires_at_ms),
                },
                credential,
            });
        }
        let route = parts
            .extensions
            .get::<MatchedPath>()
            .map(|matched| matched.as_str().to_owned());
        let peer = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|ConnectInfo(address)| address.ip());
        Err(state
            .refuse_attributed(
                &parts.headers,
                route.as_deref().unwrap_or("unknown"),
                peer,
                None,
                ApiError::unauthorized(),
                "unauthorized",
            )
            .await)
    }
}

/// `POST /principal/assertion`: one root-signed assertion for the verified caller.
///
/// Mounted only under `SUMMRISE_C1_ASSERTIONS`. The response is the envelope; the client keeps its
/// holder key and builds the proofs. One `auth` audit row names the via and the role label - never
/// the principal id, the holder key or the assertion, which is not persisted anywhere.
pub(super) async fn mint_assertion(
    State(app): State<AppState>,
    MintCaller { caller, credential }: MintCaller,
    Json(request): Json<MintRequest>,
) -> Result<Json<AssertionEnvelope>, ApiError> {
    // A credential the page carried is only a holder-binding fact: the console has no pin to verify
    // it, so it never grants authority here. It must name the key this mint is for, or the client
    // would receive an assertion its proof can never satisfy.
    if let Some(credential) = credential {
        if credential.assertion.assertion.holder != request.holder {
            return Err(app
                .deny(None, ApiError::bad_request("holder_mismatch"))
                .await);
        }
    }
    let workspace = app.workspace();
    let minted = match assertion::mint(&app.grant_key, &caller, &request, &workspace, (app.now)()) {
        Ok(minted) => minted,
        Err(refusal) => {
            let error = if refusal.is_forbidden() {
                ApiError::forbidden(refusal.code())
            } else {
                ApiError::bad_request(refusal.code())
            };
            return Err(app.deny(None, error).await);
        }
    };
    let _ = app
        .audit
        .append(&crate::audit::Entry {
            ts_ms: (app.now)(),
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
            actor: Some(caller.principal.role.as_str()),
        })
        .await;
    Ok(Json(minted.envelope))
}
