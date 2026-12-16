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
    super::origin::check_origin(origin, allowed_hosts)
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
    /// The resolved workspace root anchor the assertion verifies against (the anchor the hub
    /// boot resolved from `--root-public-key-file` / `control.root_public_key_file` / the build
    /// pin, carried by `HubAuthFacts`; never a second build-pin derivation here).
    pub(crate) root_key: Option<VerifyingKey>,
    /// The opened epoch subkey, if any: an assertion the root did not sign may be verified under
    /// it through [`Self::subkey_certificate`]. `None` is the root-only path.
    pub(crate) subkey: Option<VerifyingKey>,
    /// The root-signed certificate naming [`Self::subkey`]; the entry re-checks the chain on
    /// every request at the assertion's own epoch under the floor and not expired.
    pub(crate) subkey_certificate: Option<summrise_protocol::SubkeyCertificate>,
    /// The revocation floor the certificate is checked under (`max(configured floor, process /
    /// persisted floor)` at hub open, carried by `HubAuthFacts`).
    pub(crate) subkey_min_epoch: u64,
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
    #[allow(clippy::too_many_arguments)] // one per distinct field; a params bag would only restate EntryAuth
    pub(crate) fn new(
        sessions: EntrySessions,
        control: Arc<dyn ControlPlane>,
        root_key: Option<VerifyingKey>,
        subkey: Option<VerifyingKey>,
        subkey_certificate: Option<summrise_protocol::SubkeyCertificate>,
        subkey_min_epoch: u64,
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
            subkey,
            subkey_certificate,
            subkey_min_epoch,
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
        let admitted = self
            .verify_against_trust(&credential, context, binding)
            .map_err(|refusal| AuthError::Refused(refusal.code()))?;
        Ok(Verified {
            principal_id: admitted.principal,
            workspace,
            role: admitted.role,
            epoch: admitted.grant_epoch,
            expires_at_ms: admitted.expires_at_ms,
        })
    }

    /// Verify a page-door principal credential presented in the request header, bound to the
    /// exact `POST /mcp` wrapper the page sent.
    ///
    /// The page's portable holder key proves the assertion for a page door target (`page:<32
    /// hex>`, chosen by the page and validated by the wire proof shape) with a `PageApi` binding
    /// over the wrapper. Everything else is the same offline pass the cookie door runs: workspace
    /// pin, root/subkey chain, holder signature, audience, time, epoch, policy and replay. Returns
    /// the admitted claims so the bridge can check the target door's role rule and mint a
    /// target-bound child credential without widening them.
    pub(crate) fn verify_page_credential(
        &self,
        credential: &PrincipalCredential,
        wrapper: &Value,
    ) -> Result<crate::principal::AdmittedPrincipal, AuthError> {
        let target = credential.proof.proof.target.as_str();
        if !target.starts_with("page:") {
            return Err(AuthError::Refused(
                crate::principal::PrincipalRefusal::AudienceMismatch.code(),
            ));
        }
        let binding = RequestBinding::PageApi {
            method: "POST",
            path: "/mcp",
            body: Some(wrapper),
        };
        let pin = self
            .workspace_pin
            .as_ref()
            .map(|(workspace, epoch)| (workspace.as_str(), *epoch));
        let context = AssertionContext {
            workspace_pin: pin,
            target,
            now_ms: self.now_ms(),
            enforce_max_age: false,
            enforce_confirm: false,
            pin_confirmed: false,
        };
        self.verify_against_trust(credential, context, &binding)
            .map_err(|refusal| AuthError::Refused(refusal.code()))
    }

    /// Run one verifier pass over the entry's pinned root, with the one ordered subkey retry:
    /// root first; only a signature failure retries under the pinned epoch subkey after its
    /// root-signed certificate is re-checked at the assertion's own epoch under the floor and
    /// expiry. Nothing before the signature step has a side effect, so the retry is one decision
    /// and at most one pass can reach the replay insert.
    fn verify_against_trust(
        &self,
        credential: &PrincipalCredential,
        context: AssertionContext<'_>,
        binding: &RequestBinding<'_>,
    ) -> Result<crate::principal::AdmittedPrincipal, crate::principal::PrincipalRefusal> {
        // Root first through the one named root-acceptance arm; only a signature failure
        // retries under the pinned epoch subkey below.
        match self.root_acceptance_arm(credential, context, binding) {
            Err(crate::principal::PrincipalRefusal::BadSignature) => {
                let bad = || crate::principal::PrincipalRefusal::BadSignature;
                let (Some(root), Some(subkey), Some(certificate)) = (
                    self.root_key.as_ref(),
                    self.subkey.as_ref(),
                    self.subkey_certificate.as_ref(),
                ) else {
                    return Err(bad());
                };
                let chained = certificate
                    .verify_chain(
                        root,
                        self.subkey_min_epoch,
                        credential.assertion.assertion.grant_epoch,
                        context.now_ms,
                    )
                    .map_err(|_| bad())?;
                if chained != *subkey {
                    return Err(bad());
                }
                crate::principal::verify_with_key_for_request(
                    credential,
                    context,
                    binding,
                    &self.replay,
                    Some(subkey),
                )
            }
            other => other,
        }
    }

    /// **The root-acceptance arm (M4b retires it).** The assertion is verified against the
    /// resolved workspace root itself, before any subkey chain is consulted: a pre-M4b
    /// root-signed assertion (and every deployment with no configured epoch subkey) still
    /// verifies exactly as before. This is the console Step7 try-both rule - root first, then
    /// the configured chained subkey - and M4b deletes this one branch so only the subkey
    /// verification in [`Self::verify_against_trust`] remains. No other root-accept path may be
    /// added to this door.
    fn root_acceptance_arm(
        &self,
        credential: &PrincipalCredential,
        context: AssertionContext<'_>,
        binding: &RequestBinding<'_>,
    ) -> Result<crate::principal::AdmittedPrincipal, crate::principal::PrincipalRefusal> {
        crate::principal::verify_with_key_for_request(
            credential,
            context,
            binding,
            &self.replay,
            self.root_key.as_ref(),
        )
    }
}

/// The C3-6 WebSocket seam ([`super::ws::WsAssertionGate`]) over this door's offline check:
/// the presented assertion is verified exactly as a cookie is, bound to the upgrade's path.
/// The C3-6 WS handler ([`super::frames`]) is its production caller; the tests below prove the
/// gate against the real verifier too.
pub(crate) struct WsGate {
    auth: Arc<EntryAuth>,
    path: String,
}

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
                // The control plane's assertion is envelope JSON; the cookie carries its
                // base64url form, exactly as sign-in encodes it. Never set the raw JSON as a
                // cookie value: the verifier reads base64url and would refuse it as malformed.
                let assertion = match encode_assertion_len(&assertion) {
                    Ok(assertion) => assertion,
                    Err(_) => return signed_out(),
                };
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
/// No Access report: an edge identity is not a credential the entry verifies or mints from.
fn authenticated(verified: &Verified) -> Response {
    let mut response = Json(json!({
        "authenticated": true,
        "email": null,
        "via": "entry",
        "scope": "hub",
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
        "scope": "hub",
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
    // The cookies are the whole session here; no edge logout URL exists to follow.
    let mut response = Json(json!({})).into_response();
    let headers = response.headers_mut();
    headers.append(header::SET_COOKIE, clear_cookie(ASSERTION_COOKIE));
    headers.append(header::SET_COOKIE, clear_cookie(REFRESH_COOKIE));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// `GET /next?code=...`: redeem a one-time code, set the cookies and land on the page.
///
/// The cross-site check runs first, so a foreign navigation never reaches the exchange. A request
/// with no code (or an empty one) is a plain navigation to the page: `303 /`, no cookies, no
/// control call.
async fn next(State(auth): State<Arc<EntryAuth>>, headers: HeaderMap, uri: Uri) -> Response {
    if let Err(error) = check_sign_in(&headers, &auth.allowed_hosts) {
        return auth_error(error);
    }
    let code = Query::<std::collections::HashMap<String, String>>::try_from_uri(&uri)
        .ok()
        .and_then(|Query(params)| params.get("code").cloned())
        .filter(|code| !code.is_empty());
    let Some(code) = code else {
        return Redirect::to("/").into_response();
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
mod tests;
