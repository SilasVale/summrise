//! The MCP request/answer plumbing: reading a JSON-RPC request, mapping a channel failure onto the
//! HTTP answer, and the door/token vocabulary the refusals speak.
//!
//! Split from `http.rs` as the contiguous block from `requested_arguments` to
//! `invalid_protocol_request`: the request readers, the device and grant lookups, the bearer and
//! token refusal builders, the transaction/answer copies and the small reply detail helpers. The
//! router in `http.rs` still owns every path registration; this module owns the shapes the MCP
//! transports hand each other.

use super::*;

/// The tool a JSON-RPC request names, when it is a `tools/call`.
///
/// `Ok(None)` is any other method; `Err(())` is a `tools/call` whose `params.name` is missing or not
/// a non-empty string, which is a malformed JSON-RPC request rather than an authorization decision.
/// The arguments object of a `tools/call`, or null for any other method. The live stream describes
/// a call from these; nothing here is written to the audit file.
pub(super) fn requested_arguments(request: &Value) -> &Value {
    request
        .get("params")
        .and_then(|params| params.get("arguments"))
        .unwrap_or(&Value::Null)
}

pub(super) fn requested_tool(request: &Value) -> Result<Option<&str>, ()> {
    if request.get("method").and_then(Value::as_str) != Some("tools/call") {
        return Ok(None);
    }
    match request.get("params").and_then(|params| params.get("name")) {
        Some(Value::String(name)) if !name.is_empty() => Ok(Some(name)),
        _ => Err(()),
    }
}

/// A JSON-RPC 2.0 error answer, with the request's own id when it has one.
pub(super) fn jsonrpc_error(
    status: StatusCode,
    id: Value,
    code: i64,
    message: &str,
    data: Option<Value>,
) -> Response {
    let error = match data {
        Some(data) => json!({ "code": code, "message": message, "data": data }),
        None => json!({ "code": code, "message": message }),
    };
    (
        status,
        Json(json!({ "jsonrpc": "2.0", "id": id, "error": error })),
    )
        .into_response()
}

/// Verify a presented grant: its signature, the device it names and its expiry.
///
/// It records nothing on purpose. The custom route's caller has already proved an operator session,
/// so its refusals are audited; the standard route has no session, so a refusal before a verified
/// grant is a denial. Which log a refusal belongs to is the caller's decision, not this function's.
///
/// The authority it answers with is which key verified — the root or the configured subkey — so the
/// forwarding handler can carry that key's certificate beside the grant (see
/// [`carried_certificate`]).
pub(super) fn verify_presented(
    app: &AppState,
    device_id: &str,
    grant: &GrantEnvelope,
) -> Result<grants::VerifyAuthority, ApiError> {
    // The root anchor, plus the deployment's configured subkey when one is: a grant minted
    // by the subkey verifies here exactly as a root-signed one does, and every refusal after
    // the signature is the same closed code.
    match grants::verify_configured(
        &app.grant_key,
        app.subkey.as_ref(),
        grant,
        device_id,
        (app.now)(),
        app.workspace().grant_epoch,
    ) {
        Ok(authority) => Ok(authority),
        Err(VerifyError::BadSignature) => Err(ApiError::forbidden("invalid_grant_signature")),
        Err(VerifyError::DeviceMismatch) => Err(ApiError::forbidden("grant_device_mismatch")),
        Err(VerifyError::Expired) => Err(ApiError::forbidden("grant_expired")),
        // A revocation happened after this grant was signed. The code is the whole answer: it
        // names no workspace, device or epoch.
        Err(VerifyError::StaleEpoch) => Err(ApiError::forbidden("stale_epoch")),
    }
}

/// The certificate a forwarded grant must carry for the device to chain-check the key that verified
/// it: none for the root path, the deployment's own root-signed subkey certificate otherwise.
///
/// The certificate is the one this console already holds and verifies — at startup and again in
/// [`verify_presented`] — never one the presenter chose: a `subkey` member inside the presented
/// grant bearer is ignored, and a grant the console would not accept never reaches this function.
pub(super) fn carried_certificate(
    app: &AppState,
    authority: grants::VerifyAuthority,
) -> Option<summrise_protocol::SubkeyCertificate> {
    match authority {
        grants::VerifyAuthority::Root => None,
        // `verify_configured` answers `Subkey` only with `app.subkey` as the authority it used.
        grants::VerifyAuthority::Subkey => {
            app.subkey.as_ref().map(|subkey| subkey.certificate.clone())
        }
    }
}

/// Whether this console has the device, separate from the signature check so each route can decide
/// which refusal is a denial and which is an audited action.
pub(super) fn ensure_registered(app: &AppState, device_id: &str) -> Result<(), ApiError> {
    app.device_for(&app.principal(), device_id, WS_DEVICE_DENIED)
        .map(|_| ())
}

/// The address-shaped guard for a stream or journal cursor: a missing id keeps the existing 404,
/// while an id owned by another workspace maps the module's denial enum to `forbidden(code)` — the
/// same wire shape `subscribe_for`/`events_after_for` use at the store level. No B content crosses.
pub(super) fn owned_address(
    app: &AppState,
    device_id: &str,
    code: &'static str,
) -> Result<(), ApiError> {
    match app.device_for(&app.principal(), device_id, code) {
        Ok(_) => Ok(()),
        Err(error) if error.code() == code => Err(ApiError::forbidden(code)),
        Err(error) => Err(error),
    }
}

/// Resolve an MCP call target through the registry-backed gate, before a scope is minted or a frame
/// is forwarded. A foreign device yields only `WS_MCP_DENIED`; no device or workspace content travels.
pub(super) fn resolve_device(app: &AppState, device_id: &str) -> Result<DeviceRef, ApiError> {
    let principal = app.principal();
    crate::mcp::device_ref_for(&lock(&app.devices), device_id, &principal.workspace)
        .map_err(|McpWorkspaceDenied::WorkspaceDenied(code)| ApiError::forbidden(code))
}

/// The 404 for a door that names no machine: a wrong id, not a credential problem.
pub(super) fn unknown_device(device_id: &str) -> ApiError {
    ApiError::not_found("unknown_device").saying(format!(
        "there is no machine {} in this console's fleet; check the id on the Machines page",
        short_device_id(device_id)
    ))
}

/// The operator's own scope on one device: every tool, destructive allowed.
///
/// The operator session is the credential on `/mcp`, and the live catalogue is the same operator
/// asking the same device a read-only question. One shape, built once, so the catalogue cannot
/// become a second authorization path with weaker rules than the proxy.
pub(super) fn operator_scope(device_id: &str) -> crate::channels::TokenScope {
    crate::channels::TokenScope {
        token_id: "operator".to_owned(),
        device_id: device_id.to_owned(),
        scopes: vec!["*".to_owned()],
        allow_destructive: true,
        expires_at_ms: None,
        claims: None,
    }
}

/// Mint the grant one token authorizes for this request.
///
/// The scope is the token's, never the request's: the record's device, tools and destructive consent
/// are what get signed, for [`crate::tokens::MINTED_GRANT_LIFETIME_S`] seconds. The caller of this
/// route therefore cannot widen what the token may reach, and the device verifies this grant as it
/// verifies any other.
///
/// Why a presented API token did not become a grant.
pub(super) enum TokenRefusal {
    /// The credential itself does not resolve: unknown, revoked, expired, or not mintable. The
    /// caller is not authenticated, so this is a denial-log line, never the operator's audit. No
    /// door is named: an unauthenticated caller does not get the token's scope.
    Unauthenticated(&'static str),
    /// A live token presented at the other kind of endpoint. Carries the endpoint the token opens
    /// (e.g. `/mcp/all` or `/mcp/4c718d6e44c8…`), so the 401 can name the door instead of saying
    /// only "unauthorized".
    WrongDoor(String),
    /// A live device token for another machine. The caller *is* authenticated, so the operator's
    /// audit gets the refusal — a credential used against the wrong machine is what an audit is for.
    /// Carries the endpoint the token does open.
    ForeignDevice(String),
}

/// A device id as the page writes it: the first twelve characters and an ellipsis when cut.
///
/// The 401 names the endpoint a presented token opens; a 64-hex id in a sentence is unreadable, and
/// this is the same short form the token list's Scope cell prints.
pub(super) fn short_device_id(device_id: &str) -> String {
    let mut chars = device_id.chars();
    let short: String = chars.by_ref().take(12).collect();
    if chars.next().is_some() {
        format!("{short}…")
    } else {
        short
    }
}

/// The endpoint a token opens, as a 401 names it.
pub(super) fn token_door(record: &Token) -> String {
    match record.kind() {
        TokenKind::Fleet => "/mcp/all".to_owned(),
        TokenKind::Device => device_door(&record.device_id),
    }
}

/// One device's MCP door, as a refusal names it.
pub(super) fn device_door(device_id: &str) -> String {
    format!("/mcp/{}", short_device_id(device_id))
}

/// The 401 a bearer door gives a request whose header is missing or not a bearer.
///
/// The door and the credential it wants are in the sentence; the challenge is the HTTP half of the
/// same fact. A malformed bearer gets `invalid_token`; an absent one gets the bare challenge,
/// because no credential was presented.
pub(super) fn bearer_unauthorized(
    door: &str,
    problem: crate::mcp::BearerProblem,
    credential: &str,
) -> ApiError {
    match problem {
        crate::mcp::BearerProblem::Missing => ApiError::unauthorized()
            .saying(format!(
                "this is the MCP door at {door}; the request carried no bearer token. Send \
                 {credential} as \"Authorization: Bearer …\""
            ))
            .challenging(),
        crate::mcp::BearerProblem::NotBearer => ApiError::unauthorized()
            .saying(format!(
                "this is the MCP door at {door}; the Authorization header is not a Bearer token. \
                 Send {credential} as \"Authorization: Bearer …\""
            ))
            .challenging(),
        crate::mcp::BearerProblem::Unreadable => ApiError::unauthorized()
            .saying(format!(
                "this is the MCP door at {door}; the bearer value is neither a grant nor a token \
                 this console issued. Send {credential} as \"Authorization: Bearer …\""
            ))
            .with_invalid_bearer(),
    }
}

/// The 401 for a bearer that named itself but was not accepted.
pub(super) fn invalid_bearer(door: &str, reason: &str) -> ApiError {
    ApiError::unauthorized()
        .saying(format!("this is the MCP door at {door}; {reason}"))
        .with_invalid_bearer()
}

/// The one wire answer for an aggregate token that failed lookup or minting: 401, with the denial
/// detail the refusal names. A wrong, foreign or revoked credential is not distinguished on the
/// wire; a live token of the other kind is, because the caller already proved that credential and
/// needs to know the door it opens.
pub(super) async fn refuse_token(
    app: &AppState,
    refusal: TokenRefusal,
    headers: &HeaderMap,
    peer: Option<IpAddr>,
) -> Response {
    let (detail, error) = match refusal {
        TokenRefusal::Unauthenticated(detail) => {
            let reason = match detail {
                "expired_api_token" => {
                    "the bearer token has expired; mint a new fleet token for /mcp/all"
                }
                "stale_epoch" => {
                    "the bearer token is stale: the workspace's grants were rotated after it \
                     was minted; mint a new fleet token for /mcp/all"
                }
                "member_api_token" => {
                    "this token's role is read-only; mint a fleet token with the operator role"
                }
                _ => {
                    "the bearer token is not one this console issued, or it was revoked; mint a \
                     new fleet token for /mcp/all"
                }
            };
            (detail, invalid_bearer("/mcp/all", reason))
        }
        TokenRefusal::WrongDoor(door) => (
            "not_an_aggregate_token",
            invalid_bearer(
                "/mcp/all",
                &format!("this token is for {door}; /mcp/all takes a fleet token"),
            ),
        ),
        // The aggregate route reaches this only for a token whose list no longer contains the
        // requested device. That is not a wrong door, so it stays in the fleet's own words.
        TokenRefusal::ForeignDevice(door) => (
            "foreign_api_token",
            invalid_bearer(
                "/mcp/all",
                &format!(
                    "this token is for {door}; the requested machine is not in its fleet. Mint a \
                     token that includes it"
                ),
            ),
        ),
    };
    app.refuse_attributed(headers, "/mcp/all", peer, None, error, detail)
        .await
        .into_response()
}

/// The scope one token request is answered with, and the record that authenticated it.
pub(super) struct MintedScope {
    pub(super) scope: crate::channels::TokenScope,
    /// The token record's id: the audit names this, never the `srm_` secret.
    pub(super) token_id: String,
}

/// `Err` is the refusal kind. The wire answer is always `unauthorized`: a caller holding a wrong,
/// foreign or revoked token learns only that it was refused.
///
/// A successful signing also marks the token used, best-effort: the in-memory last use moves on
/// every exchange, the file at the store's own throttle, and a failed write does not fail this call.
pub(super) fn live_token(app: &AppState, token: &str) -> Result<Token, TokenRefusal> {
    let hash = crate::tokens::hash_token(token);
    let Some(record) = lock(&app.tokens).find_by_hash_for(&hash, &app.principal().workspace) else {
        return Err(TokenRefusal::Unauthenticated("unknown_api_token"));
    };
    // An expired token is a credential failure, checked before the scope: a caller cannot learn
    // which device it belongs to with a credential that is no longer valid.
    let now = (app.now)();
    if record
        .expires_at_ms
        .is_some_and(|expires_at| now >= expires_at)
    {
        return Err(TokenRefusal::Unauthenticated("expired_api_token"));
    }
    // A revocation event moved the workspace's epoch after this record was minted: the bearer is
    // stale even though it has not expired. A record with no epoch is legacy and is admitted.
    if record
        .grant_epoch
        .is_some_and(|epoch| epoch != app.workspace().grant_epoch)
    {
        return Err(TokenRefusal::Unauthenticated("stale_epoch"));
    }
    // The role claim is this bearer's ceiling: a member token is read-only and may not call a
    // service. An absent claim is a row written before roles existed and keeps today's behavior.
    if record.role == Some(Role::Member) {
        return Err(TokenRefusal::Unauthenticated("member_api_token"));
    }
    Ok(record)
}

/// Sign a grant from the record's own scope and mark the token used.
/// The token record's own scope, as the console forwards it: no signature, because the channel is
/// the authentication. Marking the token used happens here, after the device check.
pub(super) fn token_scope(app: &AppState, record: &Token, device_id: &str) -> MintedScope {
    lock(&app.tokens).mark_used_for(&record.hash, (app.now)(), &app.principal().workspace);

    MintedScope {
        scope: crate::channels::TokenScope {
            token_id: record.id.clone(),
            device_id: device_id.to_owned(),
            scopes: record.tools.clone(),
            allow_destructive: record.allow_destructive,
            expires_at_ms: record.expires_at_ms,
            claims: None,
        },
        token_id: record.id.clone(),
    }
}

/// A device token on `/mcp/:id`: one device only, never a fleet record.
///
/// The caller has already looked the record up. This decision is made from the record alone, before
/// the registry: a token for another machine is a wrong door, and the answer must not say whether
/// the machine it was pointed at exists.
pub(super) fn mint_token_scope_from(
    app: &AppState,
    device_id: &str,
    record: Token,
) -> Result<MintedScope, TokenRefusal> {
    match record.kind() {
        // The token authenticated; it is simply the wrong kind for this URL. Naming its own door
        // makes the first failing call say where the credential belongs.
        TokenKind::Fleet => Err(TokenRefusal::WrongDoor(token_door(&record))),
        TokenKind::Device if record.device_id != device_id => {
            Err(TokenRefusal::ForeignDevice(token_door(&record)))
        }
        TokenKind::Device => Ok(token_scope(app, &record, device_id)),
    }
}

/// An aggregate token on `/mcp/all`: the path is not a device, so the requested device is checked
/// against the record's list before anything is signed.
pub(super) fn mint_aggregate_scope_from(
    app: &AppState,
    device_id: &str,
    record: &Token,
) -> Result<MintedScope, TokenRefusal> {
    let Some(allowed) = record.device_ids.as_ref() else {
        return Err(TokenRefusal::WrongDoor(token_door(record)));
    };
    if !allowed.iter().any(|id| id == device_id) {
        return Err(TokenRefusal::ForeignDevice(token_door(record)));
    }
    Ok(token_scope(app, record, device_id))
}

/// A device's message, bounded for one row's evidence: a panel is not a log.
pub(super) fn bounded_detail(message: &str) -> String {
    message.chars().take(64).collect()
}

/// The 400 every malformed JSON-RPC request gets.
pub(super) fn invalid_protocol_request(id: Value, message: &str) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(crate::mcp::jsonrpc_error_body(id, -32600, message)),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_tool_call_is_recognized_only_for_tools_call() {
        let call = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "files.read", "arguments": {} },
        });
        assert_eq!(requested_tool(&call), Ok(Some("files.read")));

        let other = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
        assert_eq!(requested_tool(&other), Ok(None));

        let missing = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "arguments": {} },
        });
        assert_eq!(requested_tool(&missing), Err(()));

        let empty = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "" },
        });
        assert_eq!(requested_tool(&empty), Err(()));
    }

    /// A token's role claim is its ceiling at the MCP door: a member token is refused with its own
    /// detail, while operator, admin and legacy (no claim) tokens are admitted as before.
    #[tokio::test]
    async fn a_member_token_cannot_call_a_service_but_operator_and_legacy_tokens_can() {
        use crate::tokens::{Draft, TokenScope};

        let console = crate::http::ops_http_tests::real_console();
        let app = console.inner.clone();
        let here = app.workspace_id();
        let mint = |role: Option<Role>| {
            let draft = Draft {
                name: "door".to_owned(),
                scope: TokenScope::Device("ab".repeat(32)),
                tools: vec!["files.read".to_owned()],
                advertised_tools: std::collections::BTreeSet::new(),
                allow_destructive: false,
                expires_in_s: None,
                grant_epoch: None,
                role,
            };
            lock(&app.tokens)
                .create_for(draft, |_| true, 1_000, &here)
                .expect("a token is minted")
                .1
        };

        let member = mint(Some(Role::Member));
        assert!(
            matches!(
                live_token(&app, &member),
                Err(TokenRefusal::Unauthenticated("member_api_token"))
            ),
            "a member token may not call a service"
        );

        for secret in [
            mint(Some(Role::Operator)),
            mint(Some(Role::Admin)),
            mint(None),
        ] {
            assert!(
                live_token(&app, &secret).is_ok(),
                "an operator, admin or legacy token calls"
            );
        }
    }
}
