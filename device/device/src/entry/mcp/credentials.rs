//! Bearer classification and the 401 family: doors, challenges, and the exact refusal sentences.
//!
//! Ported from the retired console's MCP doors (`mcp.rs:126-250`, `http/mcp_wire.rs:189-304`);
//! the wire shapes are unchanged. A bearer is
//! classified only by shape here; token lookup and grant verification are control calls made by
//! the handlers. The build helpers below turn a refusal into the closed wire `WireError` so both
//! the handlers and their goldens use the same bytes.

use axum::http::{header, HeaderMap};

use summrise_protocol::GrantEnvelope;

use super::control::{TokenFacts, TokenRefusal};
use super::wire::WireError;

/// The permanent token prefix and exact length (`srm_` + 64 lowercase hex).
pub(crate) const TOKEN_PREFIX: &str = "srm_";
/// `srm_` plus 64 lowercase hex characters.
pub(crate) const TOKEN_LEN: usize = TOKEN_PREFIX.len() + 64;

/// Why a request's `Authorization` header is not a bearer this door can classify.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BearerProblem {
    /// No `Authorization` header at all.
    Missing,
    /// The header exists but is not `Bearer <credential>` (wrong scheme or empty token).
    NotBearer,
    /// A `Bearer` value that is neither an `srm_` token nor a grant envelope.
    Unreadable,
}

/// What a bearer-shaped `Authorization` header is.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum BearerKind {
    /// The grant envelope itself, in hex.
    Grant(GrantEnvelope),
    /// A permanent token (`srm_` plus 64 lowercase hex).
    Token(String),
}

/// A device id as the page writes it: the first twelve characters plus an ellipsis when cut.
pub(crate) fn short_device_id(device_id: &str) -> String {
    let mut chars = device_id.chars();
    let short: String = chars.by_ref().take(12).collect();
    if chars.next().is_some() {
        format!("{short}…")
    } else {
        short
    }
}

/// One device's MCP door, as a refusal names it.
pub(crate) fn device_door(device_id: &str) -> String {
    format!("/mcp/{}", short_device_id(device_id))
}

/// The endpoint a token opens, as a 401 names it: `/mcp/all` for a fleet token, the device door
/// for a device token.
pub(crate) fn token_door(facts: &TokenFacts) -> String {
    if facts.fleet {
        "/mcp/all".to_owned()
    } else {
        device_door(&facts.device_id)
    }
}

/// The credential in `Authorization: Bearer …`, parsed once.
pub(crate) fn bearer_value(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    Some(token.trim())
}

/// Classify a request that [`bearer_from_headers`] could not turn into a bearer.
pub(crate) fn bearer_problem(headers: &HeaderMap) -> BearerProblem {
    let Some(value) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
    else {
        return BearerProblem::Missing;
    };
    let Some((scheme, token)) = value.split_once(' ') else {
        return BearerProblem::NotBearer;
    };
    if !scheme.eq_ignore_ascii_case("bearer") || token.trim().is_empty() {
        return BearerProblem::NotBearer;
    }
    BearerProblem::Unreadable
}

/// The permanent token this value is, when it has the prefix and exact shape.
pub(crate) fn permanent_token(token: &str) -> Option<String> {
    let body = token.strip_prefix(TOKEN_PREFIX)?;
    let well_formed = token.len() == TOKEN_LEN
        && body
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
    well_formed.then(|| token.to_owned())
}

/// Decode a grant-shaped bearer: lowercase hex of the `GrantEnvelope` JSON.
pub(crate) fn grant_from_value(token: &str) -> Option<GrantEnvelope> {
    let bytes = summrise_mesh::keys::hex_decode(token).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Classify the `Authorization` header: a permanent token, or a grant.
pub(crate) fn bearer_from_headers(headers: &HeaderMap) -> Option<BearerKind> {
    let token = bearer_value(headers)?;
    if let Some(permanent) = permanent_token(token) {
        return Some(BearerKind::Token(permanent));
    }
    grant_from_value(token).map(BearerKind::Grant)
}

/// The 401 a bearer door gives a request whose header is missing, not a bearer, or unreadable.
///
/// `credential` is the phrase that names the credential the door wants, e.g.
/// `a fleet token (srm_…)` or `the device token (srm_…)`.
pub(crate) fn bearer_unauthorized(
    door: &str,
    problem: BearerProblem,
    credential: &str,
) -> WireError {
    match problem {
        BearerProblem::Missing => WireError::unauthorized()
            .saying(format!(
                "this is the MCP door at {door}; the request carried no bearer token. Send \
                 {credential} as \"Authorization: Bearer …\""
            ))
            .challenging(),
        BearerProblem::NotBearer => WireError::unauthorized()
            .saying(format!(
                "this is the MCP door at {door}; the Authorization header is not a Bearer token. \
                 Send {credential} as \"Authorization: Bearer …\""
            ))
            .challenging(),
        BearerProblem::Unreadable => WireError::unauthorized()
            .saying(format!(
                "this is the MCP door at {door}; the bearer value is neither a grant nor a token \
                 this console issued. Send {credential} as \"Authorization: Bearer …\""
            ))
            .with_invalid_bearer(),
    }
}

/// The 401 for a bearer that named itself but was not accepted.
pub(crate) fn invalid_bearer(door: &str, reason: &str) -> WireError {
    WireError::unauthorized()
        .saying(format!("this is the MCP door at {door}; {reason}"))
        .with_invalid_bearer()
}

/// A grant-shaped bearer on `/mcp/all`: the aggregate door takes a fleet token only.
pub(crate) fn grant_on_aggregate(door: &str) -> WireError {
    invalid_bearer(
        door,
        "a grant is not accepted here; /mcp/all takes a fleet token",
    )
}

/// The 401 for a token refusal on `/mcp/all` (T1–T4).
pub(crate) fn aggregate_token_unauthorized(door: &str, refusal: TokenRefusal) -> WireError {
    let reason = match refusal {
        TokenRefusal::Unknown => {
            "the bearer token is not one this console issued, or it was revoked; mint a new \
             fleet token for /mcp/all"
        }
        TokenRefusal::Expired => {
            "the bearer token has expired; mint a new fleet token for /mcp/all"
        }
        TokenRefusal::StaleEpoch => {
            "the bearer token is stale: the workspace's grants were rotated after it was \
             minted; mint a new fleet token for /mcp/all"
        }
        TokenRefusal::Member => {
            "this token's role is read-only; mint a fleet token with the operator role"
        }
    };
    invalid_bearer(door, reason)
}

/// The 401 for a live device token presented at `/mcp/all` (T5).
pub(crate) fn aggregate_wrong_door(door: &str, token_door: &str) -> WireError {
    invalid_bearer(
        door,
        &format!("this token is for {token_door}; /mcp/all takes a fleet token"),
    )
}

/// The 401 for a token refusal on `/mcp/:device` (T1–T4).
pub(crate) fn device_token_unauthorized(door: &str, refusal: TokenRefusal) -> WireError {
    let reason = match refusal {
        TokenRefusal::Unknown => format!(
            "the bearer token is not one this console issued, or it was revoked; mint a new \
             token for {door}"
        ),
        TokenRefusal::Expired => {
            format!("the bearer token has expired; mint a new one for {door}")
        }
        TokenRefusal::StaleEpoch => format!(
            "the bearer token is stale: the workspace's grants were rotated after it was \
             minted; mint a new one for {door}"
        ),
        TokenRefusal::Member => {
            format!(
                "this token's role is read-only; mint a token with the operator role for {door}"
            )
        }
    };
    invalid_bearer(door, &reason)
}

/// The 401 for a fleet token presented at a device endpoint.
pub(crate) fn device_wrong_endpoint(door: &str) -> WireError {
    invalid_bearer(
        door,
        "this token is for /mcp/all; a device endpoint takes a device token for that machine",
    )
}

/// The 401 for a device token presented at another machine's endpoint.
pub(crate) fn device_token_mismatch(door: &str, token_door: &str) -> WireError {
    invalid_bearer(
        door,
        &format!(
            "this token is for {token_door}; it is not accepted at another machine's endpoint"
        ),
    )
}

/// The door name for a path device id: `{door}` is the short wire id, not the peer id.
pub(crate) fn door_for_device(device_id: &str) -> String {
    device_door(device_id)
}

/// Convenience for tests and handlers: the token's door from raw facts parts.
pub(crate) fn door_for_token(device_ids: Option<&[String]>, device_id: &str) -> String {
    match device_ids {
        None => "/mcp/all".to_owned(),
        Some(_) => device_door(device_id),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use axum::http::{HeaderValue, StatusCode};
    use axum::response::IntoResponse;
    use serde_json::{json, Value};

    async fn body_json(response: axum::response::Response) -> Value {
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    fn auth_headers(value: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, HeaderValue::from_str(value).unwrap());
        headers
    }

    fn lower_hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn short_ids_keep_twelve_chars_and_ellipsis_only_when_cut() {
        assert_eq!(short_device_id("0123456789abcdef"), "0123456789ab…");
        assert_eq!(short_device_id("0123456789ab"), "0123456789ab");
        assert_eq!(device_door("0123456789abcdef"), "/mcp/0123456789ab…");
    }

    #[test]
    fn token_door_is_aggregate_for_fleet_and_device_for_device_token() {
        let mut facts = TokenFacts {
            id: "t".into(),
            fleet: true,
            device_ids: None,
            device_id: String::new(),
            tools: vec![],
            allow_destructive: false,
            workspace_hex: "11".repeat(16),
            grant_epoch: 1,
            expires_at_ms: None,
            role: summrise_protocol::Role::Operator,
        };
        assert_eq!(token_door(&facts), "/mcp/all");
        facts.fleet = false;
        facts.device_id = "0123456789abcdef".to_owned();
        assert_eq!(token_door(&facts), "/mcp/0123456789ab…");
        assert_eq!(
            door_for_token(Some(&["x".to_owned()]), "abcdef0123456789"),
            "/mcp/abcdef012345…"
        );
    }

    #[test]
    fn bearer_value_requires_the_bearer_scheme_but_not_a_particular_case() {
        assert_eq!(bearer_value(&auth_headers("Bearer srm_x")), Some("srm_x"));
        assert_eq!(
            bearer_value(&auth_headers("bearer   srm_x  ")),
            Some("srm_x")
        );
        assert_eq!(bearer_value(&auth_headers("Basic abc")), None);
        assert_eq!(bearer_value(&HeaderMap::new()), None);
    }

    #[test]
    fn bearer_problem_distinguishes_missing_not_bearer_and_unreadable() {
        assert_eq!(bearer_problem(&HeaderMap::new()), BearerProblem::Missing);
        assert_eq!(
            bearer_problem(&auth_headers("Basic abc")),
            BearerProblem::NotBearer
        );
        assert_eq!(
            bearer_problem(&auth_headers("Bearer   ")),
            BearerProblem::NotBearer
        );
        assert_eq!(
            bearer_problem(&auth_headers("Bearer deadbeef")),
            BearerProblem::Unreadable
        );
    }

    #[test]
    fn a_permanent_token_has_exactly_the_prefix_and_64_lower_hex() {
        let good = format!("srm_{}", "a1".repeat(32));
        assert_eq!(permanent_token(&good), Some(good.clone()));
        assert_eq!(permanent_token(&good.to_uppercase()), None);
        assert_eq!(permanent_token(&format!("srm_{}", "a1".repeat(31))), None);
        assert_eq!(permanent_token(&format!("srm_{}g", "a1".repeat(31))), None);
        assert_eq!(permanent_token("not-a-token"), None);
    }

    #[test]
    fn bearer_from_headers_classifies_tokens_and_grants() {
        let token = format!("srm_{}", "ab".repeat(32));
        assert_eq!(
            bearer_from_headers(&auth_headers(&format!("Bearer {token}"))),
            Some(BearerKind::Token(token))
        );
        let envelope = json!({
            "grant": {
                "device_id": "11".repeat(32),
                "tools": ["files.read"],
                "expires_at_ms": 10,
                "allow_destructive": false,
                "nonce": "",
                "grant_epoch": 1
            },
            "signature": "22".repeat(64)
        });
        let hex = lower_hex(envelope.to_string().as_bytes());
        match bearer_from_headers(&auth_headers(&format!("Bearer {hex}"))).unwrap() {
            BearerKind::Grant(grant) => assert_eq!(grant.grant.device_id, "11".repeat(32)),
            other => panic!("expected a grant, got {other:?}"),
        }
        assert_eq!(bearer_from_headers(&auth_headers("Bearer nope")), None);
        assert_eq!(bearer_from_headers(&HeaderMap::new()), None);
    }

    #[tokio::test]
    async fn shape_401_missing_and_not_bearer_carry_the_bare_challenge() {
        let missing =
            bearer_unauthorized("/mcp/all", BearerProblem::Missing, "a fleet token (srm_…)")
                .into_response();
        assert_eq!(missing.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            missing.headers().get(header::WWW_AUTHENTICATE).unwrap(),
            "Bearer realm=\"summrise-console\""
        );
        assert_eq!(
            body_json(missing).await,
            json!({
                "error": "unauthorized",
                "message": "this is the MCP door at /mcp/all; the request carried no bearer token. Send a fleet token (srm_…) as \"Authorization: Bearer …\""
            })
        );
        let not_bearer = bearer_unauthorized(
            "/mcp/all",
            BearerProblem::NotBearer,
            "a fleet token (srm_…)",
        )
        .into_response();
        assert_eq!(
            body_json(not_bearer).await["message"],
            "this is the MCP door at /mcp/all; the Authorization header is not a Bearer token. Send a fleet token (srm_…) as \"Authorization: Bearer …\""
        );
    }

    #[tokio::test]
    async fn shape_401_unreadable_and_grant_on_aggregate_carry_invalid_token() {
        let unreadable = bearer_unauthorized(
            "/mcp/all",
            BearerProblem::Unreadable,
            "a fleet token (srm_…)",
        )
        .into_response();
        assert_eq!(
            unreadable.headers().get(header::WWW_AUTHENTICATE).unwrap(),
            "Bearer realm=\"summrise-console\", error=\"invalid_token\""
        );
        assert_eq!(
            body_json(unreadable).await["message"],
            "this is the MCP door at /mcp/all; the bearer value is neither a grant nor a token this console issued. Send a fleet token (srm_…) as \"Authorization: Bearer …\""
        );
        let grant = grant_on_aggregate("/mcp/all").into_response();
        assert_eq!(
            grant.headers().get(header::WWW_AUTHENTICATE).unwrap(),
            "Bearer realm=\"summrise-console\", error=\"invalid_token\""
        );
        assert_eq!(
            body_json(grant).await["message"],
            "this is the MCP door at /mcp/all; a grant is not accepted here; /mcp/all takes a fleet token"
        );
    }

    #[tokio::test]
    async fn aggregate_token_refusals_match_the_t1_t4_sentences() {
        let cases = [
            (TokenRefusal::Unknown, "the bearer token is not one this console issued, or it was revoked; mint a new fleet token for /mcp/all"),
            (TokenRefusal::Expired, "the bearer token has expired; mint a new fleet token for /mcp/all"),
            (TokenRefusal::StaleEpoch, "the bearer token is stale: the workspace's grants were rotated after it was minted; mint a new fleet token for /mcp/all"),
            (TokenRefusal::Member, "this token's role is read-only; mint a fleet token with the operator role"),
        ];
        for (refusal, reason) in cases {
            let response = aggregate_token_unauthorized("/mcp/all", refusal).into_response();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            assert_eq!(
                response.headers().get(header::WWW_AUTHENTICATE).unwrap(),
                "Bearer realm=\"summrise-console\", error=\"invalid_token\""
            );
            assert_eq!(
                body_json(response).await,
                json!({
                    "error": "unauthorized",
                    "message": format!("this is the MCP door at /mcp/all; {reason}")
                })
            );
        }
    }

    #[tokio::test]
    async fn aggregate_wrong_door_names_the_device_door_it_opens() {
        let response = aggregate_wrong_door("/mcp/all", "/mcp/0123456789ab…").into_response();
        assert_eq!(
            body_json(response).await,
            json!({
                "error": "unauthorized",
                "message": "this is the MCP door at /mcp/all; this token is for /mcp/0123456789ab…; /mcp/all takes a fleet token"
            })
        );
    }

    #[tokio::test]
    async fn device_token_refusals_name_the_path_door() {
        let door = "/mcp/0123456789ab…";
        let refused = device_token_unauthorized(door, TokenRefusal::Expired).into_response();
        assert_eq!(
            body_json(refused).await["message"],
            format!("this is the MCP door at {door}; the bearer token has expired; mint a new one for {door}")
        );
        let member = device_token_unauthorized(door, TokenRefusal::Member).into_response();
        assert_eq!(
            body_json(member).await["message"],
            format!("this is the MCP door at {door}; this token's role is read-only; mint a token with the operator role for {door}")
        );
    }

    #[tokio::test]
    async fn wrong_endpoint_and_device_mismatch_are_closed_401s() {
        let wrong = device_wrong_endpoint("/mcp/0123456789ab…").into_response();
        assert_eq!(
            body_json(wrong).await["message"],
            "this is the MCP door at /mcp/0123456789ab…; this token is for /mcp/all; a device endpoint takes a device token for that machine"
        );
        let mismatch =
            device_token_mismatch("/mcp/0123456789ab…", "/mcp/abcdef012345…").into_response();
        assert_eq!(
            body_json(mismatch).await["message"],
            "this is the MCP door at /mcp/0123456789ab…; this token is for /mcp/abcdef012345…; it is not accepted at another machine's endpoint"
        );
    }

    #[test]
    fn refusal_details_are_the_control_audit_details() {
        assert_eq!(TokenRefusal::Unknown.detail(), "unknown_api_token");
        assert_eq!(TokenRefusal::Expired.detail(), "expired_api_token");
        assert_eq!(TokenRefusal::StaleEpoch.detail(), "stale_epoch");
        assert_eq!(TokenRefusal::Member.detail(), "member_api_token");
    }
}
