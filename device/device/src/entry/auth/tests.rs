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
    assertion_signed_by(
        holder,
        workspace,
        issued_at_ms,
        expires_at_ms,
        services,
        &root(),
    )
}

/// One assertion signed by `signing`, valid over `[issued, expires]`.
fn assertion_signed_by(
    holder: &str,
    workspace: &str,
    issued_at_ms: u64,
    expires_at_ms: u64,
    services: Option<Vec<ServiceName>>,
    signing: &SigningKey,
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
    let signature = signing.sign(claims.canonical_message().as_bytes());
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
    fixture_with_subkey(control, now_ms, None)
}

/// One entry auth, with an epoch subkey pinned (or none: the root path).
fn fixture_with_subkey(
    control: FakeControlPlane,
    now_ms: u64,
    subkey: Option<VerifyingKey>,
) -> Fixture {
    let certificate = subkey
        .map(|key| summrise_protocol::sign_subkey(&root(), 1, &key, now_ms.saturating_sub(1_000)));
    fixture_with_trust(control, now_ms, subkey, certificate, 1)
}

/// One entry auth with an explicit subkey trust set: the key, its certificate and the floor.
fn fixture_with_trust(
    control: FakeControlPlane,
    now_ms: u64,
    subkey: Option<VerifyingKey>,
    certificate: Option<summrise_protocol::SubkeyCertificate>,
    min_epoch: u64,
) -> Fixture {
    let dir = TempDir::new("entry-auth");
    let sessions = EntrySessions::open(&dir).expect("an empty store");
    let control = Arc::new(control);
    let now = Arc::new(AtomicU64::new(now_ms));
    let clock = Arc::clone(&now);
    let auth = Arc::new(EntryAuth::new(
        sessions,
        Arc::clone(&control) as Arc<dyn ControlPlane>,
        Some(root().verifying_key()),
        subkey,
        certificate,
        min_epoch,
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
    assert!(
        answer.get("access").is_none(),
        "/session carries no Access report: {answer}"
    );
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
    assert!(
        answer.get("access").is_none(),
        "the signed-out answer carries no Access report: {answer}"
    );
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
        assertion_hash: crate::principal::assertion_hash(&envelope.assertion, &envelope.signature),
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
        json!({}),
        "/logout answers the empty object: no edge logout URL"
    );
    assert_eq!(fixture.control.calls(), 1);
    assert_eq!(fixture.control.seen()[0].body["revoke"], true);
    assert!(fixture.auth.sessions.rows().is_empty());
}

/// C5c-4: the entry verifies only the assertions it minted from explicit credentials. A request
/// carrying an Access assertion or the old trusted-proxy header is just a request: it names no
/// operator, mints no session and makes no upstream call.
#[tokio::test]
async fn an_access_header_or_forwarded_user_never_signs_in_or_mints() {
    let fixture = fixture();
    let router = fixture.router();

    let mut request = get("/session", &[]);
    request.headers_mut().insert(
        "cf-access-jwt-assertion",
        "not-a-jwt".parse().expect("a header value"),
    );
    request.headers_mut().insert(
        "x-forwarded-user",
        "operator@example.com".parse().expect("a header value"),
    );
    let (status, headers, body) = ask(&router, request).await;
    assert_eq!(status, StatusCode::OK);
    let answer: Value = serde_json::from_str(&body).expect("json");
    assert_eq!(answer["authenticated"], false, "{answer}");
    assert!(answer.get("access").is_none(), "{answer}");
    assert!(
        set_cookies(&headers)
            .iter()
            .all(|cookie| cookie.contains("Max-Age=0")),
        "a signed-out probe only clears cookies: {headers:?}"
    );

    let mut request = post(
        "/auth",
        &[],
        Some(&format!("https://{HOST}")),
        &json!({}).to_string(),
    );
    request.headers_mut().insert(
        "cf-access-jwt-assertion",
        "not-a-jwt".parse().expect("a header value"),
    );
    request.headers_mut().insert(
        "x-forwarded-user",
        "operator@example.com".parse().expect("a header value"),
    );
    let (status, headers, _) = ask(&router, request).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        set_cookies(&headers).is_empty(),
        "a header-only sign-in mints no cookie"
    );
    assert_eq!(fixture.control.calls(), 0, "no exchange from a header");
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
        assertion_hash: crate::principal::assertion_hash(&envelope.assertion, &envelope.signature),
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

/// Q2: `/next` without a code (or with an empty one) is a plain navigation to the page: 303 `/`,
/// no cookie, and no exchange call.
#[tokio::test]
async fn a_next_without_a_code_lands_on_the_page() {
    let fixture = fixture();
    let router = fixture.router();
    for path in ["/next", "/next?code="] {
        let (status, headers, _body) = ask(&router, get(path, &[])).await;
        assert_eq!(status, StatusCode::SEE_OTHER, "{path}");
        assert_eq!(
            headers
                .get(header::LOCATION)
                .and_then(|value| value.to_str().ok()),
            Some("/"),
            "{path}"
        );
        assert!(set_cookies(&headers).is_empty(), "{path} sets no cookie");
        assert_eq!(
            fixture.control.calls(),
            0,
            "{path} never reaches the control plane"
        );
    }
}

/// F2: a cross-site sign-in POST carrying a login code is refused before the code is spent.
#[tokio::test]
async fn a_cross_site_sign_in_code_post_is_refused_before_spend() {
    let fixture = fixture();
    let router = fixture.router();
    let (status, headers, _body) = ask(
        &router,
        post(
            "/auth",
            &[],
            Some("https://evil.test"),
            &json!({ "code": "ab".repeat(32) }).to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(set_cookies(&headers).is_empty(), "no cookie is minted");
    assert_eq!(fixture.control.calls(), 0, "the code is never sent");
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

// ---------------------------------------------------------------------------------------------
// The pinned epoch subkey: a second accepted signer for the cookie path, never a replacement.
// ---------------------------------------------------------------------------------------------

const SUBKEY_SEED: [u8; 32] = [0x22; 32];

fn subkey() -> SigningKey {
    SigningKey::from_bytes(&SUBKEY_SEED)
}

/// The door's offline check of one assertion cookie, as `verify` reads it: the cookie value.
fn verify_cookie(auth: &EntryAuth, envelope: &AssertionEnvelope) -> Result<Verified, AuthError> {
    auth.verify(&encode_assertion(envelope), "GET", "/session", None)
}

#[test]
fn a_pinned_epoch_subkey_verifies_its_assertion_beside_the_root() {
    let pinned = fixture_with_subkey(
        FakeControlPlane::new(),
        START,
        Some(subkey().verifying_key()),
    );
    let holder = pinned.auth.holder_hex();
    let subkey_signed = assertion_signed_by(
        &holder,
        &workspace(),
        START,
        START + 300_000,
        None,
        &subkey(),
    );
    assert!(
        verify_cookie(&pinned.auth, &subkey_signed).is_ok(),
        "the pinned subkey signs for this door"
    );
    // The root is not replaced: an assertion it signed still verifies under the same pin.
    let root_signed = pinned.assertion(START, START + 300_000);
    assert!(verify_cookie(&pinned.auth, &root_signed).is_ok());

    // Without the pin the subkey's assertion is refused - no silent trust of an unknown key.
    let plain = fixture();
    let holder = plain.auth.holder_hex();
    let subkey_signed = assertion_signed_by(
        &holder,
        &workspace(),
        START,
        START + 300_000,
        None,
        &subkey(),
    );
    assert!(verify_cookie(&plain.auth, &subkey_signed).is_err());
}

/// The subkey is never trusted bare: its root-signed certificate is re-checked on every request
/// at the assertion's own epoch, under the floor and within its validity window.
#[test]
fn a_subkey_assertion_needs_a_current_chained_certificate() {
    let holder_of = |fixture: &Fixture| fixture.auth.holder_hex();

    // Expired certificate (issued past MAX_SUBKEY_CERT_AGE_MS): refused even though the root
    // signed it and the assertion's own window is valid.
    let expired_issued =
        START.saturating_sub(summrise_protocol::MAX_SUBKEY_CERT_AGE_MS.saturating_add(1_000));
    let expired_cert =
        summrise_protocol::sign_subkey(&root(), 1, &subkey().verifying_key(), expired_issued);
    let expired = fixture_with_trust(
        FakeControlPlane::new(),
        START,
        Some(subkey().verifying_key()),
        Some(expired_cert),
        1,
    );
    let assertion = assertion_signed_by(
        &holder_of(&expired),
        &workspace(),
        START,
        START + 300_000,
        None,
        &subkey(),
    );
    assert!(
        verify_cookie(&expired.auth, &assertion).is_err(),
        "an expired certificate admits nothing"
    );

    // Certificate for another epoch than the assertion names: refused.
    let wrong_epoch =
        summrise_protocol::sign_subkey(&root(), 2, &subkey().verifying_key(), START - 1_000);
    let epoch_fixture = fixture_with_trust(
        FakeControlPlane::new(),
        START,
        Some(subkey().verifying_key()),
        Some(wrong_epoch),
        1,
    );
    let assertion = assertion_signed_by(
        &holder_of(&epoch_fixture),
        &workspace(),
        START,
        START + 300_000,
        None,
        &subkey(),
    );
    assert!(
        verify_cookie(&epoch_fixture.auth, &assertion).is_err(),
        "a certificate for another epoch admits nothing"
    );

    // Certificate epoch below the floor: refused.
    let below_floor =
        summrise_protocol::sign_subkey(&root(), 1, &subkey().verifying_key(), START - 1_000);
    let floor_fixture = fixture_with_trust(
        FakeControlPlane::new(),
        START,
        Some(subkey().verifying_key()),
        Some(below_floor),
        2,
    );
    let assertion = assertion_signed_by(
        &holder_of(&floor_fixture),
        &workspace(),
        START,
        START + 300_000,
        None,
        &subkey(),
    );
    assert!(
        verify_cookie(&floor_fixture.auth, &assertion).is_err(),
        "a certificate below the floor admits nothing"
    );

    // Certificate names a different key than the configured one: refused.
    let other = SigningKey::from_bytes(&[0x23; 32]);
    let mismatch =
        summrise_protocol::sign_subkey(&root(), 1, &other.verifying_key(), START - 1_000);
    let mismatch_fixture = fixture_with_trust(
        FakeControlPlane::new(),
        START,
        Some(subkey().verifying_key()),
        Some(mismatch),
        1,
    );
    let assertion = assertion_signed_by(
        &holder_of(&mismatch_fixture),
        &workspace(),
        START,
        START + 300_000,
        None,
        &other,
    );
    assert!(
        verify_cookie(&mismatch_fixture.auth, &assertion).is_err(),
        "a certificate naming another key admits nothing"
    );
}
