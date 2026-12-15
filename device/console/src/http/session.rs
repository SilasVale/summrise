//! The operator's own session routes (`/auth`, `/session`, `/logout`): the credentials a request
//! may carry, the session they open, and the cookie the page keeps.
//!
//! Split from `http.rs` as one contiguous section: the session probe and its report, the credential
//! extraction, session creation and hashing, the logout that ends one, and the cookie lookup.
//! The router in `http.rs` still owns the path registration; this module owns the handler bodies
//! and the shapes on their wire. Its reach into the parent is the shared seams every operator
//! route uses: `AppState`/`Inner`, the forwarded identity and the cookie helpers.

use super::*;

/// `POST /auth`: exchange the operator token for a session token.
/// `GET /session`: whether this request already carries an operator identity — an Access
/// assertion, a bearer session, or the page's own cookie.
///
/// The page calls it on load: when Access verified the request, there is no token to type, and the
/// answer says so. It never returns a credential — only whether one is needed.
#[derive(serde::Serialize)]
pub(crate) struct SessionProbe {
    authenticated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    via: Option<&'static str>,
    /// What the console made of the Access identity. The page shows this when it has to draw the
    /// login box, so "Access did not sign me in" stops being indistinguishable from "the session
    /// expired an hour ago and this tab never noticed".
    access: AccessReport,
}

/// The three facts that explain a login box that appeared while Access was supposed to be the
/// identity: whether the trust is configured, whether the header arrived, and why it was refused.
#[derive(Serialize)]
pub(crate) struct AccessReport {
    pub(super) configured: bool,
    pub(super) header: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) error: Option<String>,
}

pub(crate) async fn session_probe(
    State(app): State<AppState>,
    headers: HeaderMap,
    peer: Option<ConnectInfo<SocketAddr>>,
    entry: Option<Extension<crate::entry::EntryPrincipal>>,
) -> Json<SessionProbe> {
    let (operator, access) = app.identity_from(
        &headers,
        peer.map(|ConnectInfo(address)| address.ip()),
        entry.as_ref().map(|Extension(entry)| entry),
    );
    // A page session travels in the cookie, and the probe can be asked with one: `identity` reads
    // the bearer, so the cookie is the fallback that makes `via: "session"` mean what it says.
    let operator = operator.or_else(|| {
        cookie_session(&app, &headers).map(|session| Operator {
            email: None,
            via: "session",
            role: session.role,
            principal: session.principal,
        })
    });
    match operator {
        Some(operator) => Json(SessionProbe {
            authenticated: true,
            email: operator.email,
            via: Some(operator.via),
            access,
        }),
        None => Json(SessionProbe {
            authenticated: false,
            email: None,
            via: None,
            access,
        }),
    }
}

/// Remove the session whose token hash is `token_hash`, persisting the removal before adopting it.
///
/// A session that cannot be written out must stay live: adopting the removal in memory and only
/// logging a failed save leaves the signed-out token in `sessions.json`, where the next start
/// re-admits it — a cookie accepted after logout.
pub(crate) fn end_session(app: &AppState, token_hash: &[u8; 32]) -> Result<(), String> {
    let next: Vec<crate::auth::Session> = {
        let sessions = lock(&app.sessions);
        sessions
            .iter()
            .filter(|session| !constant_time_eq(&session.token_hash, token_hash))
            .cloned()
            .collect()
    };
    crate::auth::save_sessions(&app.data, &next).map_err(|error| error.to_string())?;
    *lock(&app.sessions) = next;
    Ok(())
}

/// `POST /logout`: end the operator session this request presents.
///
/// The session list is memory, like the session itself, so removing the matching token is the whole
/// of logout. The token compared is the one the request presents, so another operator's session is
/// untouched. It answers 200 with `{"access_logout": <url or null>}`: an Access identity has no
/// in-memory token (the identity provider owns that session), so the URL is how the page ends the
/// edge's session; a request that arrived with a token or a cookie alone gets `null`, because there
/// is no edge session to end. The page clears regardless of the answer. No audit line on purpose —
/// session lifecycle is not a device action.
pub(crate) async fn logout(
    State(app): State<AppState>,
    _: OperatorSession,
    headers: HeaderMap,
) -> Response {
    // Either credential identifies the session to end; the cookie is also cleared so the browser
    // stops presenting a session the console has already forgotten.
    let token_hash = bearer_secret(&headers)
        .map(|presented| hash_of(&presented))
        .or_else(|| cookie_session(&app, &headers).map(|session| session.token_hash));
    if let Some(token_hash) = token_hash {
        if let Err(error) = end_session(&app, &token_hash) {
            eprintln!("summrise-console: the sessions could not be persisted: {error}");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    }
    // The cookie is ours; the identity is the edge's. Behind Access, clearing only ours is undone by
    // the next request the edge authenticates, so the answer names the edge's logout for the page to
    // follow — but only for a request that actually carried an assertion. A token-only operator on an
    // Access-configured console never had an edge session, and sending them to Cloudflare's logout
    // would be a dead end (this is what `/next/logout` did with a redirect before the maud pages were
    // deleted).
    let access_logout = match &app.access {
        Some(access) if crate::access::Access::carried(&headers) => access
            .issuer()
            .map(|issuer| format!("{}/cdn-cgi/access/logout", issuer.trim_end_matches('/'))),
        _ => None,
    };
    let mut response = Json(json!({ "access_logout": access_logout })).into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        clear_session_cookie(secure_cookie(&app, &headers)),
    );
    response
}

/// The sentence a refused operator token needs: what to type, and where the right value lives.
fn bad_operator_token() -> ApiError {
    ApiError::unauthorized().saying(
        "that token was not accepted; the operator token is the 64 hex characters in the file \
         named by --operator-token-file",
    )
}

/// Verify the operator's secret: a typed token, or a one-time login code. `/auth` is the caller,
/// and the denial line is written here so every sign-in failure records the same thing.
async fn operator_from_credentials(
    app: &AppState,
    code: Option<&str>,
    token: Option<&str>,
) -> Result<(), ApiError> {
    let accepted = if let Some(code) = code {
        let now = (app.now)();
        match crate::store::spend_login_code(&app.data, code, now) {
            Ok(()) => true,
            Err(reason) => {
                eprintln!("summrise-console: refused a login code: {reason}");
                return Err(app
                    .refuse_as(
                        None,
                        ApiError::unauthorized().saying(
                            "that sign-in code was not accepted; it may have expired, been used, \
                             or belong to another workspace. Mint a new one with --login-link",
                        ),
                        "bad_login_code",
                    )
                    .await);
            }
        }
    } else {
        let Some(presented) = token.and_then(hex::decode_32) else {
            return Err(app
                .refuse_as(None, bad_operator_token(), "bad_operator_token")
                .await);
        };
        constant_time_eq(&presented, &app.operator_token)
    };
    if !accepted {
        return Err(app
            .refuse_as(None, bad_operator_token(), "bad_operator_token")
            .await);
    }
    Ok(())
}

/// Mint one session, drop the expired ones, and return it with the token the caller must present.
///
/// The file is written here rather than on a timer: a session the operator can use must survive the
/// next restart, and a session that is not on disk is one a deploy forgets.
/// The console's local workspace for a sign-in. Task 8 adds `workspace` to `AppState`; until then
/// the callers below resolve it from `workspace.json` at mint time, never from a cached id.
pub(crate) fn local_workspace(app: &AppState) -> Result<Workspace, StartupError> {
    Workspace::local(&app.data).map_err(Into::into)
}

/// Mint a session, persist it, and write the audit line that says how it was bought.
///
/// `via` is one of `access`, `token`, `login-link`. The line is written here rather than at each
/// caller so no future way in can forget it: the audit is where "did the edge deliver the header?"
/// gets answered, and an answer with holes is not an answer.
pub(crate) async fn new_session(
    app: &AppState,
    via: &'static str,
    workspace: &WorkspaceId,
    role: Role,
    principal: PrincipalId,
) -> (Session, [u8; 32]) {
    let now = (app.now)();
    let token = new_session_token();
    let session = Session {
        token_hash: hash_of(&token),
        expires_at_ms: now.saturating_add(SESSION_LIFETIME_MS),
        csrf: random_32(),
        workspace: *workspace,
        // The operator token, the login code and the edge identities are the owner's way in; a
        // join passes the role its code carried and a freshly minted principal id.
        role,
        principal,
    };
    {
        let mut sessions = lock(&app.sessions);
        sessions.retain(|session| session.expires_at_ms > now);
        sessions.push(session.clone());
        if sessions.len() > MAX_SESSIONS {
            sessions.sort_by_key(|session| session.expires_at_ms);
            let excess = sessions.len() - MAX_SESSIONS;
            sessions.drain(..excess);
        }
    }
    if let Err(error) = crate::auth::save_sessions(&app.data, &lock(&app.sessions)) {
        eprintln!("summrise-console: the sessions could not be persisted: {error}");
    }
    app.record("auth", None, StatusCode::OK, Some(via)).await;
    (session, token)
}

/// The stored form of a session token: its SHA-256 bytes, never the token.
pub(crate) fn hash_of(token: &[u8; 32]) -> [u8; 32] {
    let mut hash = [0u8; 32];
    hash.copy_from_slice(&sha2::Sha256::digest(token));
    hash
}

pub(crate) async fn authenticate(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<AuthRequest>,
) -> Result<Response, ApiError> {
    // CSRF-1 phase 2 (login CSRF): a browser sign-in POST names its origin;
    // a foreign one must not mint a session into the victim's browser.
    if sign_in_origin_refused(&headers, app.allowed_origins.as_deref()) {
        return Err(app
            .refuse_as(
                None,
                ApiError::forbidden("csrf_origin_refused"),
                "sign_in_cross_origin",
            )
            .await);
    }
    operator_from_credentials(&app, request.code.as_deref(), request.token.as_deref()).await?;
    // A session is a thing that happened. It has no device, so it goes in as `auth` with the
    // detail a reader needs and nothing about the credential itself.
    let Ok(workspace) = local_workspace(&app) else {
        return Err(ApiError::internal());
    };
    let (session, token) = new_session(
        &app,
        "token",
        &workspace.id,
        Role::Admin,
        PrincipalId::OWNER,
    )
    .await;
    // THE COOKIE IS THE SESSION, and the token in the body is for clients that already speak the
    // header. Keeping a bearer in the page's JavaScript was the half-step the React port shipped
    // with: it costs a re-typed operator token on every reload, and the design's target is an
    // HttpOnly cookie the page cannot read and does not have to remember.
    let mut response = Json(AuthResponse {
        token: hex::encode(&token),
        expires_at_ms: session.expires_at_ms,
    })
    .into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        session_cookie(&token, secure_cookie(&app, &headers)),
    );
    Ok(response)
}

/// The cookie name the page uses. The console's own session, for the page and for the JSON API.
pub(crate) const SESSION_COOKIE: &str = "summrise_session";

pub(crate) fn cookie_session(app: &Inner, headers: &HeaderMap) -> Option<Session> {
    let presented = headers
        .get(header::COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .filter_map(|part| part.trim().strip_prefix("summrise_session="))
        .find_map(hex::decode_32)?;
    let now = (app.now)();
    let token_hash = hash_of(&presented);
    let sessions = lock(&app.sessions);
    sessions
        .iter()
        .find(|session| {
            constant_time_eq(&session.token_hash, &token_hash) && now < session.expires_at_ms
        })
        .cloned()
}
