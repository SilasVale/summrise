//! Browser authentication at the entry door.
//!
//! The browser signs in once, at the entry, and the entry is the only thing it ever talks to. Two
//! HttpOnly same-origin cookies carry that sign-in: the compact assertion the control plane signed,
//! and a refresh token whose hash the entry's own store keeps. Every authenticated request is
//! verified **offline** by the C1 verifier against this device's pinned workspace root key - no
//! upstream call is made to prove a cookie - and only two bootstrap moments ever reach the control
//! plane: the credential exchange that creates the session, and the refresh that rotates it.
//!
//! **The entry is the holder.** A browser cannot be trusted with an Ed25519 key, so the entry mints
//! one holder key per process, keeps it in memory, and builds the holder proof for each request it
//! serves. The assertion names that holder, so a stolen assertion cookie is worthless at another
//! entry (C1's sender constraint); the verifier's bounded replay log stops a proof from being used
//! twice in this process. Losing the key on restart only means signing in again - the brief's
//! rollback says deleting the session store is free for the same reason.
//!
//! **No assertion is ever written anywhere.** It is not logged, not put in an error body, and not
//! returned to the page: the page keeps nothing from `/auth` and re-probes `/session`.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine as _;
use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use rand_core::{OsRng, RngCore};
use serde::Deserialize;
use serde_json::{json, Value};
use summrise_protocol::principal::{HolderProof, ProofEnvelope, Role, PROOF_VERSION};
use summrise_protocol::{AssertionEnvelope, PrincipalCredential};

use super::sessions::{EntrySession, EntrySessions, REFRESH_LIFETIME_MS};
use super::upstream::{self, ControlPlane, ExchangeCredential, UpstreamError};
use super::ws::WsAssertionGate;
use crate::principal::{AssertionContext, ReplayLog, RequestBinding};

/// The assertion cookie. HttpOnly: the page never reads it.
pub(crate) const ASSERTION_COOKIE: &str = "summrise_entry";

/// The refresh cookie. HttpOnly, thirty days.
pub(crate) const REFRESH_COOKIE: &str = "summrise_entry_refresh";

/// The largest assertion a browser cookie can reliably carry. A longer one is refused with a typed
/// error instead of being set and silently dropped by the browser.
pub(crate) const MAX_ASSERTION_COOKIE_BYTES: usize = 3072;

/// The most one sign-in request body may be, before it is parsed.
const MAX_AUTH_BODY_BYTES: usize = 8 * 1024;

/// The request body bound into the proof for a page call (the brief's `PageApi` binding).
type RequestBody = Option<Value>;

/// One verified browser request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Verified {
    pub(crate) principal_id: String,
    pub(crate) workspace: String,
    pub(crate) role: Role,
    pub(crate) epoch: u64,
    pub(crate) expires_at_ms: u64,
}

/// Why an entry request was refused.
///
/// Closed and fieldless: the answer names one code and never the cookie, the assertion or a path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AuthError {
    /// No assertion or refresh cookie was presented.
    Missing,
    /// The assertion cookie is over the browser's cookie bound.
    TooLarge,
    /// The cookie is not this wire's base64 of an assertion envelope.
    Malformed,
    /// The C1 verifier refused; the value is its closed code.
    Refused(&'static str),
    /// The refresh token names no live row.
    UnknownRefresh,
    /// The origin (or the missing origin of a state-changing request) is not this door.
    CrossOrigin,
    /// The sign-in body is not one bounded credential.
    BadRequest,
    /// The sign-in body was not declared as JSON.
    UnsupportedMediaType,
    /// The upstream could not answer.
    Upstream(UpstreamError),
}

impl AuthError {
    /// The one wire code for this refusal.
    pub(crate) fn code(&self) -> &'static str {
        match self {
            AuthError::Missing => "entry_auth_required",
            AuthError::TooLarge => "entry_body_too_large",
            AuthError::Malformed => "entry_auth_required",
            AuthError::BadRequest | AuthError::UnsupportedMediaType => "bad_request",
            AuthError::Refused(_) => "entry_auth_required",
            AuthError::UnknownRefresh => "entry_auth_required",
            AuthError::CrossOrigin => "entry_cross_origin",
            AuthError::Upstream(UpstreamError::Unavailable) => "entry_upstream_unavailable",
            AuthError::Upstream(UpstreamError::Timeout) => "entry_upstream_timeout",
            AuthError::Upstream(UpstreamError::Refused(_)) | AuthError::Upstream(_) => {
                "entry_auth_required"
            }
        }
    }

    fn status(&self) -> StatusCode {
        match self {
            AuthError::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            AuthError::CrossOrigin => StatusCode::FORBIDDEN,
            AuthError::BadRequest => StatusCode::BAD_REQUEST,
            AuthError::UnsupportedMediaType => StatusCode::UNSUPPORTED_MEDIA_TYPE,
            AuthError::Upstream(UpstreamError::Unavailable) => StatusCode::SERVICE_UNAVAILABLE,
            AuthError::Upstream(UpstreamError::Timeout) => StatusCode::GATEWAY_TIMEOUT,
            _ => StatusCode::UNAUTHORIZED,
        }
    }
}

/// The cookies one request presented, parsed once.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CookieJar {
    pub(crate) assertion: Option<String>,
    pub(crate) refresh: Option<String>,
}

impl CookieJar {
    /// Read only the two cookies this door knows; anything else is ignored, never echoed.
    pub(crate) fn from_headers(headers: &HeaderMap) -> Self {
        let mut jar = CookieJar::default();
        for header in headers.get_all(header::COOKIE) {
            let Ok(text) = header.to_str() else {
                continue;
            };
            for part in text.split(';') {
                let Some((name, value)) = part.trim().split_once('=') else {
                    continue;
                };
                let slot = match name {
                    ASSERTION_COOKIE => &mut jar.assertion,
                    REFRESH_COOKIE => &mut jar.refresh,
                    _ => continue,
                };
                // A repeated cookie is ambiguous; the first wins and the rest are ignored, so a
                // smuggled second value can never be the one that is read.
                if slot.is_none() {
                    *slot = Some(value.to_owned());
                }
            }
        }
        jar
    }

    /// Whether either cookie is present.
    pub(crate) fn is_empty(&self) -> bool {
        self.assertion.is_none() && self.refresh.is_none()
    }
}

/// One Set-Cookie value with the attributes every entry cookie carries (no `Domain`: host-only).
pub(crate) fn cookie(name: &str, value: &str, max_age_s: u64) -> HeaderValue {
    let text =
        format!("{name}={value}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age={max_age_s}");
    HeaderValue::from_str(&text).expect("a valid Set-Cookie")
}

/// The clear mirror of [`cookie`], with the same attributes.
pub(crate) fn clear_cookie(name: &str) -> HeaderValue {
    cookie(name, "", 0)
}

/// The origin policy for cookie-authenticated requests.
///
/// A state-changing method needs an `Origin` that is exactly this door's HTTPS origin, or - when a
/// browser omits `Origin` - `Sec-Fetch-Site: same-origin`. `Origin: null` and foreign origins are
/// refused, and no CORS grant is ever written: a page on another origin cannot even read the
/// answer. Bearer-authenticated API clients send no cookies and are not subject to this.
pub(crate) fn check_origin(
    method: &Method,
    headers: &HeaderMap,
    allowed_hosts: &[String],
    cookies: &CookieJar,
    bearer: bool,
) -> Result<(), AuthError> {
    let state_changing = matches!(
        *method,
        Method::POST | Method::PUT | Method::DELETE | Method::PATCH
    );
    if !state_changing || bearer || cookies.is_empty() {
        return Ok(());
    }
    match headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
    {
        Some(origin) => check_origin_value(origin, allowed_hosts),
        // No Origin at all: a browser that says same-origin in its metadata may pass; anything
        // else (including no metadata) is refused, because a cookie POST with no origin is the
        // exact shape a cross-site form has.
        None => match headers
            .get("sec-fetch-site")
            .and_then(|value| value.to_str().ok())
        {
            Some(site) if site.eq_ignore_ascii_case("same-origin") => Ok(()),
            _ => Err(AuthError::CrossOrigin),
        },
    }
}

/// Whether one Origin value is exactly this door's HTTPS origin.
fn check_origin_value(origin: &str, allowed_hosts: &[String]) -> Result<(), AuthError> {
    let origin = origin.trim_end_matches('/');
    let allowed = allowed_hosts.iter().any(|host| {
        let host = host.trim_end_matches('/');
        origin.eq_ignore_ascii_case(&format!("https://{host}"))
    });
    if allowed {
        Ok(())
    } else {
        Err(AuthError::CrossOrigin)
    }
}

/// The origin policy for a request that MINTS cookies (sign-in).
///
/// Unlike an ordinary cookie call, this one needs no cookie to be dangerous: a cross-site form
/// or fetch could sign the browser into somebody else's session (login CSRF). A browser marks
/// such a request - a POST carries `Origin`, a navigation carries `Sec-Fetch-Site` - and a
/// marker that is not this door's is refused. A request carrying neither is not a browser: it
/// has no ambient cookie to ride and is left to its own credential.
pub(crate) fn check_sign_in(
    headers: &HeaderMap,
    allowed_hosts: &[String],
) -> Result<(), AuthError> {
    if let Some(origin) = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
    {
        return check_origin_value(origin, allowed_hosts);
    }
    if let Some(site) = headers
        .get("sec-fetch-site")
        .and_then(|value| value.to_str().ok())
    {
        return if site.eq_ignore_ascii_case("same-origin") || site.eq_ignore_ascii_case("none") {
            Ok(())
        } else {
            Err(AuthError::CrossOrigin)
        };
    }
    Ok(())
}

/// Lowercase hex of `bytes`.
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// OS randomness, as lowercase hex - the one source of tokens and nonces here.
pub(crate) fn random_hex(bytes: usize) -> String {
    let mut buffer = vec![0u8; bytes];
    OsRng.fill_bytes(&mut buffer);
    hex(&buffer)
}

/// SHA-256, lowercase hex: how a refresh token is stored.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    hex(&sha2::Sha256::digest(bytes))
}

/// Everything the entry's auth handlers read.
pub struct EntryAuth {
    /// The bounded refresh store.
    pub(crate) sessions: EntrySessions,
    /// The two bootstrap calls to the control plane.
    pub(crate) control: Arc<dyn ControlPlane>,
    /// This process's holder key: the private half never leaves the process.
    pub(crate) holder: SigningKey,
    /// The workspace root key the assertion verifies against (the compile-time pin in production).
    pub(crate) root_key: Option<VerifyingKey>,
    /// `(workspace hex, epoch floor)`, or `None` on a device that has not enrolled.
    pub(crate) workspace_pin: Option<(String, u64)>,
    /// The page door's proof target: `page:<32 hex>`.
    pub(crate) target: String,
    /// The Host values this door answers; the origin policy reads the same list.
    pub(crate) allowed_hosts: Arc<Vec<String>>,
    /// The clock, injected so expiry is testable.
    pub(crate) now: Arc<dyn Fn() -> u64 + Send + Sync>,
    /// Bounded, per-process proof replay log.
    replay: ReplayLog,
}

impl EntryAuth {
    /// Build the auth state with a fresh holder key.
    pub(crate) fn new(
        sessions: EntrySessions,
        control: Arc<dyn ControlPlane>,
        root_key: Option<VerifyingKey>,
        workspace_pin: Option<(String, u64)>,
        target: String,
        allowed_hosts: Arc<Vec<String>>,
        now: Arc<dyn Fn() -> u64 + Send + Sync>,
    ) -> Self {
        let mut seed = [0u8; 32];
        OsRng.fill_bytes(&mut seed);
        Self {
            sessions,
            control,
            holder: SigningKey::from_bytes(&seed),
            root_key,
            workspace_pin,
            target,
            allowed_hosts,
            now,
            replay: ReplayLog::with_capacity(crate::principal::ENTRY_REPLAY_CAP),
        }
    }

    /// The holder public key, 64 hex, as the control plane will sign it into an assertion.
    pub(crate) fn holder_hex(&self) -> String {
        hex(self.holder.verifying_key().as_bytes())
    }

    fn now_ms(&self) -> u64 {
        (self.now)()
    }

    /// Verify one assertion cookie for this request, offline.
    ///
    /// The cookie is the assertion envelope; the proof is built here from the process holder key
    /// and bound to `(method, path, body)`. C1's verifier does the rest - root signature,
    /// workspace pin, audience, time, epoch, role, freshness, replay - in one pass.
    pub(crate) fn verify(
        &self,
        assertion_cookie: &str,
        method: &str,
        path: &str,
        body: RequestBody,
    ) -> Result<Verified, AuthError> {
        if assertion_cookie.len() > MAX_ASSERTION_COOKIE_BYTES {
            return Err(AuthError::TooLarge);
        }
        let envelope = decode_assertion(assertion_cookie)?;
        let now = self.now_ms();
        let binding = RequestBinding::PageApi {
            method,
            path,
            body: body.as_ref(),
        };
        let proof = HolderProof {
            v: PROOF_VERSION,
            assertion_hash: crate::principal::assertion_hash(
                &envelope.assertion,
                &envelope.signature,
            ),
            nonce: random_hex(16),
            issued_at_ms: now,
            target: self.target.clone(),
            request_hash: binding.hash(),
        };
        self.verify_proof(&envelope, proof, &binding)
    }

    /// The C1 pass for one already-built proof: the holder key is this process's, so a proof can
    /// only be signed here. Split out so a test can present the *same* proof twice and observe the
    /// replay refusal.
    fn verify_proof(
        &self,
        envelope: &AssertionEnvelope,
        proof: HolderProof,
        binding: &RequestBinding<'_>,
    ) -> Result<Verified, AuthError> {
        let now = self.now_ms();
        let signature = self.holder.sign(proof.canonical_message().as_bytes());
        let workspace = envelope.assertion.workspace.clone();
        let credential = PrincipalCredential {
            assertion: envelope.clone(),
            proof: ProofEnvelope {
                proof,
                signature: hex(&signature.to_bytes()),
            },
        };
        let pin = self
            .workspace_pin
            .as_ref()
            .map(|(workspace, epoch)| (workspace.as_str(), *epoch));
        let context = AssertionContext {
            workspace_pin: pin,
            target: &self.target,
            now_ms: now,
            enforce_max_age: false,
            enforce_confirm: false,
            pin_confirmed: false,
        };
        let admitted = crate::principal::verify_with_key_for_request(
            &credential,
            context,
            binding,
            &self.replay,
            self.root_key.as_ref(),
        )
        .map_err(|refusal| AuthError::Refused(refusal.code()))?;
        Ok(Verified {
            principal_id: admitted.principal,
            workspace,
            role: admitted.role,
            epoch: admitted.grant_epoch,
            expires_at_ms: admitted.expires_at_ms,
        })
    }
}

/// The C3-6 WebSocket seam ([`super::ws::WsAssertionGate`]) over this door's offline check:
/// the presented assertion is verified exactly as a cookie is, bound to the upgrade's path.
/// Nothing calls it until the WS handler lands (C3-6, blocked on the C3-4 upstream); the
/// tests below prove the gate against the real verifier meanwhile.
#[allow(dead_code)]
pub(crate) struct WsGate {
    auth: Arc<EntryAuth>,
    path: String,
}

#[allow(dead_code)]
impl WsGate {
    /// A gate for upgrades to `path` (the matrix row the handler will mount).
    pub(crate) fn new(auth: Arc<EntryAuth>, path: String) -> WsGate {
        WsGate { auth, path }
    }
}

impl WsAssertionGate for WsGate {
    fn valid(&self, assertion: Option<&str>) -> bool {
        match assertion {
            Some(cookie) => self.auth.verify(cookie, "GET", &self.path, None).is_ok(),
            None => false,
        }
    }
}

/// The verified assertion's envelope JSON text, for the control plane's own re-verification.
///
/// The cookie carries `base64url(envelope JSON)`; the console's `verify_assertion` eats the JSON
/// text (bounded there), so the relay hands it the decoded-and-reserialized envelope - never the
/// cookie value. Callers must call this only for a cookie [`EntryAuth::verify`] has just admitted:
/// the text is a credential, so it is returned to the caller alone - never logged, never put in an
/// error body or an audit row.
pub(crate) fn assertion_text(cookie: &str) -> Result<String, AuthError> {
    let envelope = decode_assertion(cookie)?;
    serde_json::to_string(&envelope.to_value()).map_err(|_| AuthError::Malformed)
}

/// Decode the cookie: base64url (no padding) of the assertion envelope JSON.
fn decode_assertion(cookie: &str) -> Result<AssertionEnvelope, AuthError> {
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(cookie)
        .map_err(|_| AuthError::Malformed)?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| AuthError::Malformed)?;
    AssertionEnvelope::from_value(&value).map_err(|_| AuthError::Malformed)
}

/// Encode one assertion envelope as the cookie value.
pub(crate) fn encode_assertion(envelope: &AssertionEnvelope) -> String {
    let text = serde_json::to_vec(&envelope.to_value()).expect("a wire shape");
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(text)
}

/// The one error answer: a closed code and the status, never the cookie or the path.
pub(crate) fn auth_error(error: AuthError) -> Response {
    let mut response = (
        error.status(),
        Json(json!({ "error": error.code(), "status": error.status().as_u16() })),
    )
        .into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// What one refresh attempt produced.
enum RefreshOutcome {
    /// This request rotated the token and got a new assertion and refresh token.
    Rotated {
        session: EntrySession,
        assertion: String,
        refresh: String,
        expires_at_ms: u64,
    },
    /// Another request rotated first: reuse its row, set no cookie.
    Shared(EntrySession),
}

impl EntryAuth {
    /// Refresh under the row's lock, so concurrent requests share one upstream call.
    async fn refresh(&self, presented: &str) -> Result<RefreshOutcome, AuthError> {
        let hash = sha256_hex(presented.as_bytes());
        let lock = self.sessions.rotation_lock(&hash);
        let _guard = lock.lock().await;
        let now = self.now_ms();
        // Re-read after the wait: another request may have rotated the row already.
        if !self.sessions.is_current(&hash) {
            let session = self
                .sessions
                .resolve(&hash, now)
                .map_err(|_| AuthError::UnknownRefresh)?;
            return Ok(RefreshOutcome::Shared(session));
        }
        self.sessions
            .resolve(&hash, now)
            .map_err(|_| AuthError::UnknownRefresh)?;
        let credential =
            upstream::refresh(&*self.control, &self.holder_hex(), presented, false, None)
                .await
                .map_err(AuthError::Upstream)?;
        let rotated = self
            .sessions
            .rotate(&hash, &credential.refresh, now)
            .map_err(|_| AuthError::UnknownRefresh)?;
        Ok(RefreshOutcome::Rotated {
            session: rotated.session,
            assertion: credential.assertion,
            refresh: credential.refresh,
            expires_at_ms: credential.expires_at_ms,
        })
    }
}

/// The sign-in body: exactly one of a typed token or a one-time code.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthRequest {
    #[serde(default)]
    token: Option<String>,
    #[serde(default)]
    code: Option<String>,
}

/// `POST /auth`: exchange a credential for the two cookies. The assertion is never returned.
async fn authenticate(
    State(auth): State<Arc<EntryAuth>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(error) = check_sign_in(&headers, &auth.allowed_hosts) {
        return auth_error(error);
    }
    let declared_json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .eq_ignore_ascii_case("application/json")
        });
    if !declared_json {
        return auth_error(AuthError::UnsupportedMediaType);
    }
    if body.len() > MAX_AUTH_BODY_BYTES {
        return auth_error(AuthError::TooLarge);
    }
    let Ok(request) = serde_json::from_slice::<AuthRequest>(&body) else {
        return auth_error(AuthError::BadRequest);
    };
    let credential = match (request.token.as_deref(), request.code.as_deref()) {
        (Some(token), None) => ExchangeCredential::Token(token),
        (None, Some(code)) => ExchangeCredential::Code(code),
        _ => return auth_error(AuthError::BadRequest),
    };
    match upstream::exchange(&*auth.control, &auth.holder_hex(), credential).await {
        Ok(credential) => sign_in(&auth, credential).await,
        Err(error) => auth_error(AuthError::Upstream(error)),
    }
}

/// Store the session row, set both cookies and answer the exchange.
async fn sign_in(auth: &EntryAuth, credential: upstream::EntryCredential) -> Response {
    let now = auth.now_ms();
    let session = EntrySession {
        id: random_hex(8),
        refresh_hash: sha256_hex(credential.refresh.as_bytes()),
        csrf: random_hex(32),
        principal_id: credential.principal_id.clone(),
        workspace: credential.workspace.clone(),
        role: credential.role,
        epoch: credential.epoch,
        expires_at_ms: now.saturating_add(REFRESH_LIFETIME_MS),
        created_at_ms: now,
    };
    if let Err(error) = auth.sessions.insert(session, now) {
        eprintln!("summrise-device: the entry session could not be stored: {error}");
        return auth_error(AuthError::Upstream(UpstreamError::Malformed));
    }
    let assertion = match encode_assertion_len(&credential.assertion) {
        Ok(assertion) => assertion,
        Err(error) => return auth_error(error),
    };
    let max_age = credential.expires_at_ms.saturating_sub(now) / 1000;
    let mut response = Json(json!({
        "token": "",
        "expires_at_ms": credential.expires_at_ms,
    }))
    .into_response();
    let headers = response.headers_mut();
    headers.append(
        header::SET_COOKIE,
        cookie(ASSERTION_COOKIE, &assertion, max_age),
    );
    headers.append(
        header::SET_COOKIE,
        cookie(
            REFRESH_COOKIE,
            &credential.refresh,
            REFRESH_LIFETIME_MS / 1000,
        ),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// Encode an assertion for a cookie, refusing one a browser would drop.
fn encode_assertion_len(assertion: &str) -> Result<String, AuthError> {
    let value: Value = serde_json::from_str(assertion).map_err(|_| AuthError::Malformed)?;
    let envelope = AssertionEnvelope::from_value(&value).map_err(|_| AuthError::Malformed)?;
    let encoded = encode_assertion(&envelope);
    if encoded.len() > MAX_ASSERTION_COOKIE_BYTES {
        return Err(AuthError::TooLarge);
    }
    Ok(encoded)
}

/// `GET /session`: the assertion cookie's facts, refreshed when it has expired, or a signed-out
/// answer that clears the cookies.
async fn session(State(auth): State<Arc<EntryAuth>>, headers: HeaderMap, uri: Uri) -> Response {
    let cookies = CookieJar::from_headers(&headers);
    let path = uri.path().to_owned();
    if let Some(assertion) = &cookies.assertion {
        match auth.verify(assertion, "GET", &path, None) {
            Ok(verified) => return authenticated(&verified),
            Err(AuthError::TooLarge | AuthError::Malformed) => {
                return signed_out();
            }
            Err(_) => {}
        }
    }
    // No usable assertion: one shared refresh, if the browser has a refresh cookie.
    if let Some(refresh) = &cookies.refresh {
        match auth.refresh(refresh).await {
            Ok(RefreshOutcome::Rotated {
                session,
                assertion,
                refresh,
                expires_at_ms,
            }) => {
                let max_age = expires_at_ms.saturating_sub(auth.now_ms()) / 1000;
                let mut response = authenticated(&Verified {
                    principal_id: session.principal_id,
                    workspace: session.workspace,
                    role: session.role,
                    epoch: session.epoch,
                    expires_at_ms,
                });
                let headers = response.headers_mut();
                headers.append(
                    header::SET_COOKIE,
                    cookie(ASSERTION_COOKIE, &assertion, max_age),
                );
                headers.append(
                    header::SET_COOKIE,
                    cookie(REFRESH_COOKIE, &refresh, REFRESH_LIFETIME_MS / 1000),
                );
                return response;
            }
            Ok(RefreshOutcome::Shared(session)) => {
                return authenticated(&Verified {
                    principal_id: session.principal_id,
                    workspace: session.workspace,
                    role: session.role,
                    epoch: session.epoch,
                    expires_at_ms: session.expires_at_ms,
                });
            }
            Err(_) => return signed_out(),
        }
    }
    signed_out()
}

/// The `/session` shape the page already reads (`api.ts:4-12`), with the entry's own facts.
fn authenticated(verified: &Verified) -> Response {
    let mut response = Json(json!({
        "authenticated": true,
        "email": null,
        "via": "entry",
        "access": { "configured": false, "header": false },
        "principal_id": verified.principal_id,
        "workspace": verified.workspace,
        "role": verified.role.as_str(),
        "expires_at_ms": verified.expires_at_ms,
    }))
    .into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The signed-out answer: the page redraws its sign-in, and both cookies are cleared.
fn signed_out() -> Response {
    let mut response = Json(json!({
        "authenticated": false,
        "email": null,
        "via": "entry",
        "access": { "configured": false, "header": false },
    }))
    .into_response();
    let headers = response.headers_mut();
    headers.append(header::SET_COOKIE, clear_cookie(ASSERTION_COOKIE));
    headers.append(header::SET_COOKIE, clear_cookie(REFRESH_COOKIE));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// `POST /logout`: clear both cookies, retire the row, and ask the control plane to revoke.
///
/// The upstream revocation is best effort by contract: the browser is signed out here whatever
/// the control plane answers, and a refresh that could not be revoked still expires.
async fn logout(State(auth): State<Arc<EntryAuth>>, headers: HeaderMap) -> Response {
    let cookies = CookieJar::from_headers(&headers);
    if let Err(error) = check_origin(
        &Method::POST,
        &headers,
        &auth.allowed_hosts,
        &cookies,
        false,
    ) {
        return auth_error(error);
    }
    if let Some(refresh) = &cookies.refresh {
        let hash = sha256_hex(refresh.as_bytes());
        if let Ok(session) = auth.sessions.resolve(&hash, auth.now_ms()) {
            let _ = auth.sessions.remove(&session.id);
        }
        // The assertion rides along when it is still readable: the control plane verifies it for
        // the record, while the refresh hash is what actually ends the session.
        let assertion = cookies.assertion.clone();
        let _ = upstream::refresh(
            &*auth.control,
            &auth.holder_hex(),
            refresh,
            true,
            assertion.as_deref(),
        )
        .await;
    }
    let mut response = Json(json!({ "access_logout": Value::Null })).into_response();
    let headers = response.headers_mut();
    headers.append(header::SET_COOKIE, clear_cookie(ASSERTION_COOKIE));
    headers.append(header::SET_COOKIE, clear_cookie(REFRESH_COOKIE));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// `GET /next?code=...`: redeem a one-time code, set the cookies and land on the page.
async fn next(State(auth): State<Arc<EntryAuth>>, headers: HeaderMap, uri: Uri) -> Response {
    if let Err(error) = check_sign_in(&headers, &auth.allowed_hosts) {
        return auth_error(error);
    }
    let code = Query::<std::collections::HashMap<String, String>>::try_from_uri(&uri)
        .ok()
        .and_then(|Query(params)| params.get("code").cloned());
    let Some(code) = code else {
        return auth_error(AuthError::BadRequest);
    };
    match upstream::exchange(
        &*auth.control,
        &auth.holder_hex(),
        ExchangeCredential::Code(&code),
    )
    .await
    {
        Ok(credential) => {
            let signed_in = sign_in(&auth, credential).await;
            if !signed_in.status().is_success() {
                return signed_in;
            }
            let mut response = Redirect::to("/").into_response();
            for value in signed_in.headers().get_all(header::SET_COOKIE) {
                response
                    .headers_mut()
                    .append(header::SET_COOKIE, value.clone());
            }
            response
        }
        Err(UpstreamError::Refused(_)) => auth_error(AuthError::Missing),
        Err(error) => auth_error(AuthError::Upstream(error)),
    }
}

/// The C3-3 routes, mounted beside the page on the entry's public router.
pub(crate) fn auth_router(auth: Arc<EntryAuth>) -> Router {
    Router::new()
        .route("/auth", post(authenticate))
        .route("/next", get(next))
        .route("/logout", post(logout))
        .route("/session", get(session))
        .with_state(auth)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    use axum::body::Body;
    use axum::http::Request;
    use summrise_protocol::principal::{Audience, Policy, PrincipalAssertion, ASSERTION_VERSION};
    use summrise_protocol::{EntryReply, ServiceName};
    use tower::ServiceExt as _;

    use crate::entry::upstream::fake::FakeControlPlane;
    use crate::test_support::TempDir;

    const ROOT_SEED: [u8; 32] = [0x11; 32];
    const TARGET: &str = "page:00112233445566778899aabbccddeeff";
    const HOST: &str = "entry.test";
    const START: u64 = 1_700_000_000_000;

    fn root() -> SigningKey {
        SigningKey::from_bytes(&ROOT_SEED)
    }

    fn workspace() -> String {
        "07".repeat(16)
    }

    /// One root-signed assertion for `holder`, valid over `[issued, expires]`.
    fn assertion_for(
        holder: &str,
        workspace: &str,
        issued_at_ms: u64,
        expires_at_ms: u64,
        services: Option<Vec<ServiceName>>,
    ) -> AssertionEnvelope {
        let claims = PrincipalAssertion {
            v: ASSERTION_VERSION,
            workspace: workspace.to_owned(),
            principal: "00".repeat(16),
            role: Role::Operator,
            services,
            grant_epoch: 1,
            issued_at_ms,
            expires_at_ms,
            audience: Audience::Workspace,
            policy: Policy::Open,
            holder: holder.to_owned(),
            allow_destructive: false,
            nonce: random_hex(16),
        };
        let signature = root().sign(claims.canonical_message().as_bytes());
        AssertionEnvelope {
            assertion: claims,
            signature: hex(&signature.to_bytes()),
        }
    }

    /// One exchange/refresh answer carrying `envelope` and `refresh`.
    fn reply_for(envelope: &AssertionEnvelope, refresh: &str) -> EntryReply {
        EntryReply::ok(json!({
            "assertion": serde_json::to_string(&envelope.to_value()).expect("json"),
            "refresh": refresh,
            "expires_at_ms": envelope.assertion.expires_at_ms,
            "principal_id": envelope.assertion.principal,
            "workspace": envelope.assertion.workspace,
            "role": envelope.assertion.role.as_str(),
            "epoch": envelope.assertion.grant_epoch,
        }))
    }

    /// One entry auth under test, with an injected clock and a scripted control plane.
    struct Fixture {
        auth: Arc<EntryAuth>,
        control: Arc<FakeControlPlane>,
        now: Arc<AtomicU64>,
        _dir: TempDir,
    }

    fn fixture_with(control: FakeControlPlane, now_ms: u64) -> Fixture {
        let dir = TempDir::new("entry-auth");
        let sessions = EntrySessions::open(&dir).expect("an empty store");
        let control = Arc::new(control);
        let now = Arc::new(AtomicU64::new(now_ms));
        let clock = Arc::clone(&now);
        let auth = Arc::new(EntryAuth::new(
            sessions,
            Arc::clone(&control) as Arc<dyn ControlPlane>,
            Some(root().verifying_key()),
            Some((workspace(), 1)),
            TARGET.to_owned(),
            Arc::new(vec![HOST.to_owned()]),
            Arc::new(move || clock.load(Ordering::SeqCst)),
        ));
        Fixture {
            auth,
            control,
            now,
            _dir: dir,
        }
    }

    fn fixture() -> Fixture {
        fixture_with(FakeControlPlane::new(), START)
    }

    impl Fixture {
        fn router(&self) -> Router {
            auth_router(Arc::clone(&self.auth))
        }

        fn now(&self) -> u64 {
            self.now.load(Ordering::SeqCst)
        }

        fn advance(&self, by_ms: u64) {
            self.now.fetch_add(by_ms, Ordering::SeqCst);
        }

        fn assertion(&self, issued_at_ms: u64, expires_at_ms: u64) -> AssertionEnvelope {
            assertion_for(
                &self.auth.holder_hex(),
                &workspace(),
                issued_at_ms,
                expires_at_ms,
                None,
            )
        }

        /// A live assertion, minted now.
        fn live(&self) -> AssertionEnvelope {
            self.assertion(self.now(), self.now() + 300_000)
        }
    }

    fn assertion_cookie(envelope: &AssertionEnvelope) -> String {
        format!("{}={}", ASSERTION_COOKIE, encode_assertion(envelope))
    }

    fn get(path: &str, cookies: &[&str]) -> Request<Body> {
        let mut builder = Request::builder().method("GET").uri(path);
        if !cookies.is_empty() {
            builder = builder.header(header::COOKIE, cookies.join("; "));
        }
        builder.body(Body::empty()).expect("a request")
    }

    fn post(path: &str, cookies: &[&str], origin: Option<&str>, body: &str) -> Request<Body> {
        let mut builder = Request::builder()
            .method("POST")
            .uri(path)
            .header(header::CONTENT_TYPE, "application/json");
        if !cookies.is_empty() {
            builder = builder.header(header::COOKIE, cookies.join("; "));
        }
        if let Some(origin) = origin {
            builder = builder.header(header::ORIGIN, origin);
        }
        builder
            .body(Body::from(body.to_owned()))
            .expect("a request")
    }

    async fn ask(router: &Router, request: Request<Body>) -> (StatusCode, HeaderMap, String) {
        let response = router
            .clone()
            .oneshot(request)
            .await
            .expect("the router answers");
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .expect("a body");
        (
            status,
            headers,
            String::from_utf8(bytes.to_vec()).expect("utf8"),
        )
    }

    fn set_cookies(headers: &HeaderMap) -> Vec<String> {
        headers
            .get_all(header::SET_COOKIE)
            .iter()
            .map(|value| value.to_str().expect("ASCII").to_owned())
            .collect()
    }

    fn cookie_value<'a>(cookies: &'a [String], name: &str) -> Option<&'a str> {
        cookies
            .iter()
            .find_map(|cookie| cookie.strip_prefix(&format!("{name}=")))
            .map(|rest| rest.split(';').next().unwrap_or(""))
    }

    #[tokio::test]
    async fn a_credential_exchange_sets_two_httponly_cookies_and_returns_no_assertion() {
        let fixture = fixture();
        let envelope = fixture.live();
        let assertion_text = serde_json::to_string(&envelope.to_value()).expect("json");
        fixture
            .control
            .answer(vec![Ok(reply_for(&envelope, &"ab".repeat(32)))]);
        let router = fixture.router();
        let (status, headers, body) = ask(
            &router,
            post(
                "/auth",
                &[],
                Some(&format!("https://{HOST}")),
                &json!({ "token": "cd".repeat(32) }).to_string(),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let cookies = set_cookies(&headers);
        assert_eq!(cookies.len(), 2, "one assertion, one refresh: {cookies:?}");
        for cookie in &cookies {
            assert!(cookie.contains("HttpOnly"));
            assert!(cookie.contains("Secure"));
            assert!(cookie.contains("SameSite=Lax"));
            assert!(cookie.contains("Path=/"));
            assert!(!cookie.contains("Domain"));
        }
        assert!(cookie_value(&cookies, ASSERTION_COOKIE).is_some());
        assert!(cookie_value(&cookies, REFRESH_COOKIE).is_some());
        let answer: Value = serde_json::from_str(&body).expect("json");
        assert_eq!(answer["token"], "");
        assert_eq!(answer["expires_at_ms"], envelope.assertion.expires_at_ms);
        assert!(
            !body.contains(&assertion_text) && !body.contains(&encode_assertion(&envelope)),
            "the assertion is never returned to the page"
        );
        assert_eq!(fixture.control.calls(), 1);
        assert_eq!(
            fixture.control.seen()[0].body["holder"],
            fixture.auth.holder_hex()
        );
    }

    #[tokio::test]
    async fn a_bad_credential_is_401_and_sets_no_cookie() {
        let fixture = fixture();
        fixture
            .control
            .answer(vec![Ok(EntryReply::refused("bad_credential"))]);
        let router = fixture.router();
        let (status, headers, body) = ask(
            &router,
            post(
                "/auth",
                &[],
                Some(&format!("https://{HOST}")),
                &json!({ "token": "cd".repeat(32) }).to_string(),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(set_cookies(&headers).is_empty(), "no cookie on a refusal");
        assert!(!body.contains("bad_credential") || body.contains("entry_auth_required"));
        assert!(!body.contains(&"cd".repeat(32)));
    }

    #[tokio::test]
    async fn a_valid_cookie_is_verified_without_any_upstream_call() {
        let fixture = fixture();
        let envelope = fixture.live();
        let router = fixture.router();
        let (status, _headers, body) =
            ask(&router, get("/session", &[&assertion_cookie(&envelope)])).await;
        assert_eq!(status, StatusCode::OK);
        let answer: Value = serde_json::from_str(&body).expect("json");
        assert_eq!(answer["authenticated"], true);
        assert_eq!(answer["via"], "entry");
        assert_eq!(answer["workspace"], workspace());
        assert_eq!(answer["role"], "operator");
        assert_eq!(fixture.control.calls(), 0, "offline verification");
    }

    #[test]
    fn the_ws_gate_accepts_only_a_live_assertion() {
        let fixture = fixture();
        let gate = WsGate::new(Arc::clone(&fixture.auth), "/ops/frames".to_owned());
        let live = encode_assertion(&fixture.live());
        assert!(
            gate.valid(Some(&live)),
            "a live assertion opens the upgrade"
        );
        assert!(!gate.valid(None), "no assertion presented: refused");
        assert!(
            !gate.valid(Some("forged")),
            "a malformed assertion: refused"
        );
        let expired = encode_assertion(&fixture.assertion(START - 1_200_000, START - 600_000));
        assert!(!gate.valid(Some(&expired)), "an expired assertion: refused");
        assert_eq!(fixture.control.calls(), 0, "the gate never calls upstream");
    }

    #[tokio::test]
    async fn an_expired_assertion_is_refused_and_clears_the_cookies() {
        let fixture = fixture();
        let envelope = fixture.assertion(START - 1_200_000, START - 600_000);
        let router = fixture.router();
        let (status, headers, body) =
            ask(&router, get("/session", &[&assertion_cookie(&envelope)])).await;
        assert_eq!(status, StatusCode::OK);
        let answer: Value = serde_json::from_str(&body).expect("json");
        assert_eq!(answer["authenticated"], false);
        let cookies = set_cookies(&headers);
        assert_eq!(cookies.len(), 2);
        for cookie in &cookies {
            assert!(cookie.contains("Max-Age=0"), "cleared: {cookie}");
        }
    }

    #[tokio::test]
    async fn a_tampered_assertion_is_refused() {
        let fixture = fixture();
        let mut envelope = fixture.live();
        envelope.assertion.role = Role::Admin;
        let router = fixture.router();
        let (_status, _headers, body) =
            ask(&router, get("/session", &[&assertion_cookie(&envelope)])).await;
        let answer: Value = serde_json::from_str(&body).expect("json");
        assert_eq!(answer["authenticated"], false);
    }

    #[tokio::test]
    async fn an_assertion_for_another_workspace_is_refused() {
        let fixture = fixture();
        let envelope = assertion_for(
            &fixture.auth.holder_hex(),
            &"08".repeat(16),
            fixture.now(),
            fixture.now() + 300_000,
            None,
        );
        let router = fixture.router();
        let (_status, _headers, body) =
            ask(&router, get("/session", &[&assertion_cookie(&envelope)])).await;
        let answer: Value = serde_json::from_str(&body).expect("json");
        assert_eq!(answer["authenticated"], false);
    }

    #[tokio::test]
    async fn a_replayed_assertion_nonce_is_refused() {
        let fixture = fixture();
        let envelope = fixture.live();
        let now = fixture.now();
        let binding = RequestBinding::PageApi {
            method: "GET",
            path: "/session",
            body: None,
        };
        let proof = HolderProof {
            v: PROOF_VERSION,
            assertion_hash: crate::principal::assertion_hash(
                &envelope.assertion,
                &envelope.signature,
            ),
            nonce: random_hex(16),
            issued_at_ms: now,
            target: TARGET.to_owned(),
            request_hash: binding.hash(),
        };
        assert!(fixture
            .auth
            .verify_proof(&envelope, proof.clone(), &binding)
            .is_ok());
        assert_eq!(
            fixture.auth.verify_proof(&envelope, proof, &binding).err(),
            Some(AuthError::Refused("replay"))
        );
    }

    #[tokio::test]
    async fn the_refresh_cookie_rotates_once_and_the_old_one_dies_after_the_grace_window() {
        let fixture = fixture();
        let expired = fixture.assertion(START - 1_200_000, START - 600_000);
        let fresh = fixture.assertion(START, START + 300_000);
        fixture.control.answer(vec![
            Ok(reply_for(&fresh, &"ef".repeat(32))),
            // A second upstream answer must not be consumed: the old token is shared, not rotated.
            Ok(reply_for(&fresh, &"aa".repeat(32))),
        ]);
        let refresh = "ab".repeat(32);
        fixture
            .auth
            .sessions
            .insert(
                EntrySession {
                    id: "01".to_owned(),
                    refresh_hash: sha256_hex(refresh.as_bytes()),
                    csrf: random_hex(32),
                    principal_id: "00".repeat(16),
                    workspace: workspace(),
                    role: Role::Operator,
                    epoch: 1,
                    expires_at_ms: START + 60_000,
                    created_at_ms: START,
                },
                START,
            )
            .unwrap();
        let refresh_cookie = format!("{REFRESH_COOKIE}={refresh}");
        let router = fixture.router();
        let (status, headers, body) = ask(
            &router,
            get("/session", &[&assertion_cookie(&expired), &refresh_cookie]),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let answer: Value = serde_json::from_str(&body).expect("json");
        assert_eq!(answer["authenticated"], true);
        let cookies = set_cookies(&headers);
        assert_eq!(
            cookie_value(&cookies, REFRESH_COOKIE),
            Some("ef".repeat(32).as_str())
        );
        assert_eq!(fixture.control.calls(), 1);

        // Inside the grace window the old token still authenticates, but rotates nothing.
        let (_, headers, body) = ask(
            &router,
            get("/session", &[&assertion_cookie(&expired), &refresh_cookie]),
        )
        .await;
        assert_eq!(
            serde_json::from_str::<Value>(&body).expect("json")["authenticated"],
            true
        );
        assert!(cookie_value(&set_cookies(&headers), REFRESH_COOKIE).is_none());
        assert_eq!(fixture.control.calls(), 1, "one refresh served both");

        // Past the grace window it is gone.
        fixture.advance(crate::entry::sessions::REFRESH_GRACE_MS + 1);
        let (_, _headers, body) = ask(
            &router,
            get("/session", &[&assertion_cookie(&expired), &refresh_cookie]),
        )
        .await;
        assert_eq!(
            serde_json::from_str::<Value>(&body).expect("json")["authenticated"],
            false
        );
    }

    #[tokio::test]
    async fn concurrent_requests_share_one_refresh() {
        let fixture = fixture_with(
            FakeControlPlane::new().with_delay(std::time::Duration::from_millis(20)),
            START,
        );
        let expired = fixture.assertion(START - 1_200_000, START - 600_000);
        let fresh = fixture.assertion(START, START + 300_000);
        fixture.control.answer(vec![
            Ok(reply_for(&fresh, &"ef".repeat(32))),
            Ok(reply_for(&fresh, &"aa".repeat(32))),
        ]);
        let refresh = "ab".repeat(32);
        fixture
            .auth
            .sessions
            .insert(
                EntrySession {
                    id: "01".to_owned(),
                    refresh_hash: sha256_hex(refresh.as_bytes()),
                    csrf: random_hex(32),
                    principal_id: "00".repeat(16),
                    workspace: workspace(),
                    role: Role::Operator,
                    epoch: 1,
                    expires_at_ms: START + 60_000,
                    created_at_ms: START,
                },
                START,
            )
            .unwrap();
        let router = fixture.router();
        let refresh_cookie = format!("{REFRESH_COOKIE}={refresh}");
        let one = get("/session", &[&assertion_cookie(&expired), &refresh_cookie]);
        let two = get("/session", &[&assertion_cookie(&expired), &refresh_cookie]);
        let (first, second) = tokio::join!(ask(&router, one), ask(&router, two));
        assert_eq!(first.0, StatusCode::OK);
        assert_eq!(second.0, StatusCode::OK);
        assert_eq!(fixture.control.calls(), 1, "one upstream refresh, not two");
    }

    #[tokio::test]
    async fn logout_clears_both_cookies_and_asks_for_revocation() {
        let fixture = fixture();
        let envelope = fixture.live();
        let refresh = "ab".repeat(32);
        let login = {
            let now = fixture.now();
            EntrySession {
                id: "01".to_owned(),
                refresh_hash: sha256_hex(refresh.as_bytes()),
                csrf: random_hex(32),
                principal_id: "00".repeat(16),
                workspace: workspace(),
                role: Role::Operator,
                epoch: 1,
                expires_at_ms: now + 60_000,
                created_at_ms: now,
            }
        };
        fixture.auth.sessions.insert(login, fixture.now()).unwrap();
        fixture
            .control
            .answer(vec![Ok(EntryReply::ok(json!({ "revoked": true })))]);
        let router = fixture.router();
        let (status, headers, body) = ask(
            &router,
            post(
                "/logout",
                &[
                    &assertion_cookie(&envelope),
                    &format!("{REFRESH_COOKIE}={refresh}"),
                ],
                Some(&format!("https://{HOST}")),
                "",
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let cookies = set_cookies(&headers);
        assert!(cookie_value(&cookies, ASSERTION_COOKIE).is_some_and(str::is_empty));
        assert!(cookie_value(&cookies, REFRESH_COOKIE).is_some_and(str::is_empty));
        assert_eq!(
            serde_json::from_str::<Value>(&body).expect("json"),
            json!({ "access_logout": null })
        );
        assert_eq!(fixture.control.calls(), 1);
        assert_eq!(fixture.control.seen()[0].body["revoke"], true);
        assert!(fixture.auth.sessions.rows().is_empty());
    }

    #[tokio::test]
    async fn a_cross_site_post_with_a_valid_cookie_is_refused_by_origin() {
        let fixture = fixture();
        let envelope = fixture.live();
        let router = fixture.router();
        let (status, _headers, body) = ask(
            &router,
            post(
                "/logout",
                &[&assertion_cookie(&envelope)],
                Some("https://evil.test"),
                "",
            ),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(body.contains("entry_cross_origin"));
        assert!(
            !_headers.contains_key("access-control-allow-origin"),
            "no CORS is ever granted"
        );
    }

    #[tokio::test]
    async fn a_cookie_request_without_origin_is_refused_for_state_changing_methods() {
        let fixture = fixture();
        let envelope = fixture.live();
        let router = fixture.router();
        let (status, _headers, body) = ask(
            &router,
            post("/logout", &[&assertion_cookie(&envelope)], None, ""),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(body.contains("entry_cross_origin"));
    }

    /// F1: the proof is checked against the request actually served, not a hardcoded one.
    #[tokio::test]
    async fn a_proof_is_bound_to_the_request_it_was_made_for() {
        let fixture = fixture();
        let envelope = fixture.live();
        let one = RequestBinding::PageApi {
            method: "GET",
            path: "/session",
            body: None,
        };
        let other_body = json!({ "device": "01" });
        let two = RequestBinding::PageApi {
            method: "POST",
            path: "/logout",
            body: Some(&other_body),
        };
        assert_ne!(one.hash(), two.hash());
        let proof = HolderProof {
            v: PROOF_VERSION,
            assertion_hash: crate::principal::assertion_hash(
                &envelope.assertion,
                &envelope.signature,
            ),
            nonce: random_hex(16),
            issued_at_ms: fixture.now(),
            target: TARGET.to_owned(),
            request_hash: one.hash(),
        };
        assert!(fixture
            .auth
            .verify_proof(&envelope, proof.clone(), &one)
            .is_ok());
        assert_eq!(
            fixture.auth.verify_proof(&envelope, proof, &two).err(),
            Some(AuthError::Refused("request_mismatch")),
            "a proof for one request never serves another"
        );
    }

    /// F2: sign-in mints cookies, so it is origin-checked even with no cookie to ride.
    #[tokio::test]
    async fn a_cross_site_sign_in_post_is_refused_by_origin() {
        let fixture = fixture();
        let router = fixture.router();
        let (status, headers, _body) = ask(
            &router,
            post(
                "/auth",
                &[],
                Some("https://evil.test"),
                &json!({ "token": "cd".repeat(32) }).to_string(),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(set_cookies(&headers).is_empty(), "no cookie is minted");
        assert_eq!(fixture.control.calls(), 0, "the credential is never sent");
    }

    /// F2: the sign-in body must be declared JSON, so a cross-origin form cannot post it.
    #[tokio::test]
    async fn a_sign_in_post_must_declare_json() {
        let fixture = fixture();
        let router = fixture.router();
        let request = Request::builder()
            .method("POST")
            .uri("/auth")
            .header(header::ORIGIN, format!("https://{HOST}"))
            .header(header::CONTENT_TYPE, "text/plain")
            .body(Body::from(json!({ "token": "cd".repeat(32) }).to_string()))
            .expect("a request");
        let (status, headers, _body) = ask(&router, request).await;
        assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert!(set_cookies(&headers).is_empty());
        assert_eq!(fixture.control.calls(), 0);
    }

    /// F2: `/next` is a GET that mints cookies, so a cross-site navigation is refused.
    #[tokio::test]
    async fn a_cross_site_next_navigation_is_refused() {
        let fixture = fixture();
        let router = fixture.router();
        let request = Request::builder()
            .method("GET")
            .uri("/next?code=abcdef")
            .header("sec-fetch-site", "cross-site")
            .body(Body::empty())
            .expect("a request");
        let (status, headers, _body) = ask(&router, request).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(set_cookies(&headers).is_empty());
        assert_eq!(fixture.control.calls(), 0);
    }

    #[tokio::test]
    async fn no_assertion_appears_in_a_log_line_or_error_body() {
        let fixture = fixture();
        let envelope = fixture.live();
        let encoded = encode_assertion(&envelope);
        let mut tampered = envelope.clone();
        tampered.assertion.principal = "11".repeat(16);
        let expired = fixture.assertion(START - 1_200_000, START - 600_000);
        let router = fixture.router();
        let bodies = vec![
            ask(
                &router,
                get("/session", &[&format!("{ASSERTION_COOKIE}={encoded}")]),
            )
            .await
            .2,
            ask(&router, get("/session", &[&assertion_cookie(&tampered)]))
                .await
                .2,
            ask(&router, get("/session", &[&assertion_cookie(&expired)]))
                .await
                .2,
            ask(
                &router,
                get(
                    "/session",
                    &[&format!("{ASSERTION_COOKIE}={}", "a".repeat(4000))],
                ),
            )
            .await
            .2,
            ask(
                &router,
                post(
                    "/auth",
                    &[],
                    Some("https://evil.test"),
                    &json!({ "token": "cd".repeat(32) }).to_string(),
                ),
            )
            .await
            .2,
        ];
        for body in bodies {
            assert!(!body.contains(&encoded), "the assertion leaked: {body}");
            assert!(!body.contains(&envelope.assertion.nonce));
            assert!(!body.contains(&envelope.signature));
        }
    }

    #[tokio::test]
    async fn an_oversized_assertion_is_refused_rather_than_set_as_a_cookie() {
        let fixture = fixture();
        // An assertion a browser would drop: 32 service names at the 64-byte maximum.
        let services: Vec<ServiceName> = (0..32)
            .map(|index| {
                let name = format!("{index:02}{}", "a".repeat(62));
                ServiceName::parse(&name).expect("a valid service name")
            })
            .collect();
        let large = assertion_for(
            &fixture.auth.holder_hex(),
            &workspace(),
            fixture.now(),
            fixture.now() + 300_000,
            Some(services),
        );
        let encoded = encode_assertion(&large);
        assert!(
            encoded.len() > MAX_ASSERTION_COOKIE_BYTES,
            "the fixture must be over the bound: {}",
            encoded.len()
        );
        fixture
            .control
            .answer(vec![Ok(reply_for(&large, &"ab".repeat(32)))]);
        let router = fixture.router();
        let (status, headers, _body) = ask(
            &router,
            post(
                "/auth",
                &[],
                Some(&format!("https://{HOST}")),
                &json!({ "token": "cd".repeat(32) }).to_string(),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        assert!(
            cookie_value(&set_cookies(&headers), ASSERTION_COOKIE).is_none(),
            "an oversized assertion is never set"
        );

        // The same cookie on a request is refused before it is decoded.
        let (_, _headers, body) = ask(
            &router,
            get("/session", &[&format!("{ASSERTION_COOKIE}={encoded}")]),
        )
        .await;
        assert_eq!(
            serde_json::from_str::<Value>(&body).expect("json")["authenticated"],
            false
        );
    }
}
