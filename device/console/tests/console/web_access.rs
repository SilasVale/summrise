//! the web surface: sign-in, sessions, access headers and served pages.

use crate::common::{
    audit_lines, c1_assertions, get, hex, post_json, router_env, send, send_bytes, send_text,
    send_with_headers, with_entry_principal, Fixture, DAY_MS, MINUTE_MS,
};
use axum::body::Body;
use axum::http::header;
use axum::http::Request;
use axum::http::StatusCode;
use serde_json::json;
use serde_json::Value;
use sha2::Digest;
use sha2::Sha256;
use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;
use std::time::UNIX_EPOCH;

/// C5c-4: silent Access and trusted-proxy operator identity retire. The flags that configured
/// them are gone, so naming one is an unknown argument (not a silently ignored value).
#[test]
fn retired_access_and_trusted_proxy_flags_are_unknown() {
    let base = ["--grant-key-file", "grant.key", "--data", "data"];
    for (flag, value) in [
        ("--access-jwks", "jwks.json"),
        ("--access-aud", "aud"),
        ("--access-issuer", "https://team.cloudflareaccess.com"),
        ("--trusted-proxy", "100.85.163.159"),
    ] {
        let mut values = base.to_vec();
        values.extend([flag, value]);
        let parsed = summrise_console::Config::parse(values.iter().map(Into::into));
        assert!(
            matches!(
                parsed,
                Err(summrise_console::ConfigError::UnknownArgument(ref argument))
                    if argument == flag
            ),
            "{flag} must no longer be a console flag"
        );
    }
}

/// C5c-4/C5c-5 retired-behavior pin: a request carrying an Access assertion or the old
/// trusted-proxy header is just a request. It names no operator, mints no session and is audited
/// as no Access refusal — the console believes only the entry principal the entry dispatch
/// verified in-process, and it keeps no session route to exchange a credential at.
#[tokio::test]
async fn an_access_header_or_forwarded_user_never_becomes_an_operator() {
    let fixture = Fixture::new("retired-edge-headers");
    let with_edge_headers = |request: Request<Body>| {
        let (mut parts, body) = request.into_parts();
        parts.headers.insert(
            "cf-access-jwt-assertion",
            "eyJhbGciOiJSUzI1NiJ9.eyJlbWFpbCI6ImV2aWxAZXhhbXBsZS5jb20ifQ.x"
                .parse()
                .expect("a header value"),
        );
        parts.headers.insert(
            "x-forwarded-user",
            "operator@example.com".parse().expect("a header value"),
        );
        Request::from_parts(parts, body)
    };

    let (status, body) = send(fixture.app(), with_edge_headers(get("/health"))).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.get("access_configured").is_none(),
        "an edge header changes nothing /health reports: {body}"
    );

    let (status, _) = send(fixture.app(), with_edge_headers(get("/installer"))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, headers, _) = send_text(fixture.app(), with_edge_headers(get("/next"))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(headers.get(header::SET_COOKIE).is_none());
    assert!(headers.get(header::LOCATION).is_none());

    // The retired session rows are closed 404s with edge headers too: nothing is minted or cleared.
    for (label, request) in [
        ("POST /auth", post_json("/auth", json!({}))),
        ("GET /session", get("/session")),
        ("POST /logout", post_json("/logout", json!({}))),
        ("POST /join", post_json("/join", json!({}))),
    ] {
        let (status, headers, _) = send_text(fixture.app(), with_edge_headers(request)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{label}");
        assert!(
            headers.get(header::SET_COOKIE).is_none(),
            "{label}: an edge header mints no session"
        );
        assert!(
            headers.get(header::LOCATION).is_none(),
            "{label}: nothing redirects"
        );
    }

    let lines = audit_lines(&fixture);
    assert!(
        lines.is_empty(),
        "no sign-in and no Access refusal is audited: {lines:?}"
    );
    assert!(
        lines.iter().all(|line| line["detail"] != "access refused"),
        "the retired Access refusal is never audited: {lines:?}"
    );
}

/// C5c-4: `/health` no longer reports whether an Access trust was configured.
#[tokio::test]
async fn health_reports_no_access_configured_field() {
    let fixture = Fixture::new("health-no-access");
    let (status, body) = send(fixture.app(), get("/health")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.get("access_configured").is_none(),
        "/health names no Access fact: {body}"
    );
}

/// A path the router does not own is a plain 404, whichever caller asks: a typo never becomes a
/// login wall and never redirects into a page the console no longer serves.
#[tokio::test]
async fn an_unknown_path_is_a_plain_404() {
    let fixture = Fixture::new("not-found");
    // Anonymous: the 404 is the same answer whoever asks, so a typo never becomes a login wall.
    let (status, headers, body) = send_text(fixture.app(), get("/next/no-such-page")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        None,
        "there is no fallback page: {body}"
    );
    assert!(body.is_empty(), "the path is not echoed: {body}");
}

/// **THE ENTRY IS THE PAGE ORIGIN NOW (C5c-3).** The console mounts no page, no brand asset and no
/// `/events` stream, and the old page-shaped fallback is gone: every page-shaped path is a closed
/// 404 — no HTML, no `Location` into a page, no cookie.
#[tokio::test]
async fn the_console_serves_no_page_and_never_redirects_to_one() {
    let fixture = Fixture::new("no-page-surface");
    for path in [
        "/",
        "/?code=one-time",
        "/app",
        "/next",
        "/next?code=one-time",
        "/events",
        "/favicon.ico",
        "/assets/icon.png",
        "/assets/icon-16.png",
        "/assets/icon-32.png",
        // A typed path that the old fallback redirected to `/#<path>`.
        "/activity",
        "/device/abc",
    ] {
        let (status, headers, body) = send_text(fixture.app(), get(path)).await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "{path}: the console serves no page and no page-shaped fallback"
        );
        assert!(
            headers.get(header::LOCATION).is_none(),
            "{path}: no redirect into a page"
        );
        assert!(
            headers.get(header::SET_COOKIE).is_none(),
            "{path}: a closed 404 mints no session"
        );
        assert!(
            body.is_empty(),
            "{path}: the closed answer has no body: {body}"
        );
    }
}

/// The page reads `features.service_uri` from this answer to decide whether the aggregate `device`
/// argument accepts `mcp://<service>` (ADR `arch-a3-namespace-design.md` N3). It is a versioned
/// capability number, not a boolean: `1` is the first version, and a page ignores a number it does
/// not know. An answer without the member is the older-console path, which the page's own test
/// covers (`App.test.tsx`, "sends the bare service name when the console does not advertise the
/// URI capability").
#[tokio::test]
async fn health_advertises_the_service_uri_capability() {
    // The P4 router flag adds an optional member to this same answer; hold the process-wide
    // lock so this test pins the flag-off shape whatever else runs in parallel.
    let _env = router_env();
    // The C1 mint flag is process-wide too: a parallel suite may hold it on (adding the
    // `assertion` member), so this test pins it off under its own lock rather than
    // asserting the whole features object.
    let _c1 = c1_assertions(false);
    let fixture = Fixture::new("health-features");
    let (status, body) = send(fixture.app(), get("/health")).await;
    assert_eq!(status, StatusCode::OK);
    for (field, want) in [
        ("service_uri", 1),
        ("cutover", 0),
        ("data_plane", 0),
        ("presence_view", 1),
        ("control_ack", 1),
    ] {
        assert_eq!(
            body["features"][field],
            json!(want),
            "the page compares the versioned number for {field}: {body}"
        );
    }
    assert!(
        body["features"].get("resolve").is_none(),
        "the router member stays absent while its flag is explicitly off: {body}"
    );
    // Adding a member is the compatible direction: every field an older client reads is still
    // there, under the same name.
    for field in [
        "status",
        "devices",
        "online",
        "uptime_s",
        "max_queued_frames",
        "version",
    ] {
        assert!(
            body.get(field).is_some(),
            "the older field {field} is gone: {body}"
        );
    }
}

/// P4-4: `features.resolve` is the router's capability member - present as the versioned number
/// `1` only while `SUMMRISE_P4_ROUTER` is exactly `1`, absent otherwise. A page that does not see
/// it keeps today's behavior, and `service_uri` is unaffected either way.
#[tokio::test]
async fn the_health_capability_is_absent_only_when_the_flag_is_explicitly_zero() {
    let env = router_env();
    let fixture = Fixture::new("health-resolve-feature");
    let features = || async {
        let (status, body) = send(fixture.app(), get("/health")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["features"].clone()
    };

    env.set(false);
    let off = features().await;
    assert!(
        off.get("resolve").is_none(),
        "an explicit `0` advertises no router capability: {off}"
    );
    assert_eq!(off["service_uri"], json!(1));

    env.set(true);
    let on = features().await;
    assert_eq!(on["resolve"], json!(1), "the flag on advertises it: {on}");
    assert_eq!(on["service_uri"], json!(1));

    // The door's own parse: anything but exactly `0` is on, unset included.
    std::env::set_var("SUMMRISE_P4_ROUTER", "true");
    let truthy = features().await;
    assert_eq!(truthy["resolve"], json!(1), "\"true\" is not `0`: {truthy}");
    std::env::remove_var("SUMMRISE_P4_ROUTER");
    let unset = features().await;
    assert!(
        unset.get("resolve") == Some(&json!(1)),
        "unset is the default-on state: {unset}"
    );
}

/// C1: `features.assertion` is the page's capability member for the holder start - present as the
/// versioned number `1` only while `SUMMRISE_C1_ASSERTIONS` is on (the mint route is mounted), and
/// absent otherwise. A page that does not see it never starts a holder, so the default console
/// keeps its cookie path byte for byte.
#[tokio::test]
async fn health_advertises_the_principal_assertion_capability() {
    let off = c1_assertions(false);
    let fixture = Fixture::new("health-assertion-feature-off");
    let (status, body) = send(fixture.app(), get("/health")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body["features"].get("assertion").is_none(),
        "the flag off advertises no assertion capability: {body}"
    );
    assert_eq!(body["features"]["service_uri"], json!(1));
    drop(fixture);
    drop(off);

    let _on = c1_assertions(true);
    let fixture = Fixture::new("health-assertion-feature-on");
    let (status, body) = send(fixture.app(), get("/health")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["features"]["assertion"],
        json!(1),
        "the flag on advertises it: {body}"
    );
}

#[tokio::test]
async fn no_console_answer_is_cacheable() {
    // A cached answer outlives a deploy, and a cached 404 or closed page path outlives a route
    // removal: every answer the console gives carries `Cache-Control: no-store`.
    let fixture = Fixture::new("no-store");

    // The console serves no page: the closed 404s are no-store too.
    for uri in ["/", "/app", "/next", "/events", "/favicon.ico"] {
        let (status, headers, _) = send_with_headers(fixture.app(), get(uri)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
        assert_eq!(
            headers
                .get(header::CACHE_CONTROL)
                .and_then(|value| value.to_str().ok()),
            Some("no-store"),
            "{uri} is no-store like every other answer"
        );
    }

    for (uri, request) in [
        ("/health", get("/health")),
        ("/installer", with_entry_principal(get("/installer"))),
    ] {
        let (status, headers, _) = send_with_headers(fixture.app(), request).await;
        assert_eq!(status, StatusCode::OK, "{uri}");
        assert_eq!(
            headers
                .get(header::CACHE_CONTROL)
                .and_then(|value| value.to_str().ok()),
            Some("no-store"),
            "{uri} is an answer for one request"
        );
    }
}

/// The console refuses framing on every surviving row, not only on the sign-in surface it retired
/// in C5c-5: a clickjacked installer download or health answer is still the console answering as
/// someone else's page. The global `no_store` layer adds `X-Frame-Options: DENY` to every answer.
#[tokio::test]
async fn the_console_refuses_framing_on_every_surviving_row() {
    let fixture = Fixture::new("console-frame");
    for (label, request) in [
        ("GET /health", get("/health")),
        ("GET /installer", with_entry_principal(get("/installer"))),
    ] {
        let (status, headers, _) = send_text(fixture.app(), request).await;
        assert_eq!(status, StatusCode::OK, "{label}");
        assert_eq!(
            headers
                .get("x-frame-options")
                .expect("the header")
                .to_str()
                .expect("ASCII"),
            "DENY",
            "{label}"
        );
    }
}

/// **C5c-5: THE CONSOLE KEEPS NO BROWSER SESSION.** `/auth`, `/session`, `/logout` and `/join`
/// are retired rows, not closed doors: the hub entry is where a browser signs in (`POST /auth`,
/// `GET /next`, `GET /session`, `POST /logout`). A legacy `sessions.json` row and its bearer/cookie
/// are never read, a legacy `login.code` is never touched, and the console writes none of these
/// files and no `auth` audit line.
#[tokio::test]
async fn the_console_keeps_no_browser_session() {
    let fixture = Fixture::new("no-browser-session");
    let data = &fixture.config.data;
    let workspace: Value = serde_json::from_slice(
        &fs::read(data.join("workspace.json")).expect("the workspace file exists"),
    )
    .expect("the workspace is JSON");
    let workspace_id = workspace["id"].as_str().expect("a workspace id").to_owned();

    // A signed-in row an older console build left behind: a live, well-formed session for this
    // workspace. It must never be accepted and the file must never be rewritten.
    let stale_token = "ab".repeat(32);
    let stale_token_bytes: [u8; 32] = [0xab; 32];
    let sessions = data.join("sessions.json");
    let seeded = json!([{
        "token_hash": hex(&Sha256::digest(stale_token_bytes)),
        "csrf": hex(&[0x22; 32]),
        "expires_at_ms": fixture.now_ms() + DAY_MS,
        "workspace": workspace_id,
        "role": "admin",
        "principal": "00".repeat(32),
    }]);
    fs::write(&sessions, seeded.to_string()).expect("the legacy sessions file");
    let seeded_before = fs::read(&sessions).expect("the legacy file reads");

    // A legacy login code at the old console path: never read, never spent.
    let login_code = data.join("login.code");
    let code = "a".repeat(64);
    fs::write(
        &login_code,
        json!({ "code": code, "expires_at_ms": fixture.now_ms() + MINUTE_MS }).to_string(),
    )
    .expect("the legacy login code file");
    let code_before = fs::read(&login_code).expect("the legacy file reads");

    // Nothing that was a session route is a console route: no answer is a refusal, a redirect or a
    // cookie — each is the router's closed 404 with an empty body and no credential surface.
    let retired: Vec<(&str, Request<Body>)> = vec![
        (
            "POST /auth (valid-looking token)",
            post_json("/auth", json!({ "token": hex(&[0x11; 32]) })),
        ),
        (
            "POST /auth (bad token)",
            post_json("/auth", json!({ "token": "00".repeat(32) })),
        ),
        (
            "POST /auth (legacy code)",
            post_json("/auth", json!({ "code": code })),
        ),
        ("GET /session", get("/session")),
        (
            "GET /session (stale cookie)",
            Request::builder()
                .method("GET")
                .uri("/session")
                .header(header::COOKIE, format!("summrise_session={stale_token}"))
                .body(Body::empty())
                .expect("the request builds"),
        ),
        (
            "POST /logout (no credential)",
            Request::builder()
                .method("POST")
                .uri("/logout")
                .body(Body::empty())
                .expect("the request builds"),
        ),
        (
            "POST /logout (stale cookie)",
            Request::builder()
                .method("POST")
                .uri("/logout")
                .header(header::COOKIE, format!("summrise_session={stale_token}"))
                .body(Body::empty())
                .expect("the request builds"),
        ),
        (
            "POST /join",
            post_json("/join", json!({ "code": "00".repeat(32) })),
        ),
    ];
    for (label, request) in retired {
        let (status, headers, body) = send_with_headers(fixture.app(), request).await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "{label}: a retired route answers the closed 404, not a session refusal"
        );
        assert!(
            headers.get(header::SET_COOKIE).is_none(),
            "{label}: no route mints or clears a cookie"
        );
        assert!(
            headers.get(header::LOCATION).is_none(),
            "{label}: no route redirects"
        );
        assert!(
            headers.get(header::ALLOW).is_none(),
            "{label}: an unregistered path names no methods"
        );
        assert!(body.is_null(), "{label}: the closed answer has no body");
    }

    // A stale session credential is not an identity: neither its bearer nor its cookie opens the
    // surviving operator route.
    let bearer = Request::builder()
        .method("GET")
        .uri("/installer")
        .header(header::AUTHORIZATION, format!("Bearer {stale_token}"))
        .body(Body::empty())
        .expect("the request builds");
    let (status, _) = send(fixture.app(), bearer).await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "a legacy sessions.json bearer is never accepted"
    );
    let cookie = Request::builder()
        .method("GET")
        .uri("/installer")
        .header(header::COOKIE, format!("summrise_session={stale_token}"))
        .body(Body::empty())
        .expect("the request builds");
    let (status, _) = send(fixture.app(), cookie).await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "a legacy sessions.json cookie is never accepted"
    );

    // No way in wrote an `auth` line, nothing wrote `sessions.json`, and the pre-seeded legacy
    // files are exactly the bytes they were.
    assert!(
        audit_lines(&fixture).is_empty(),
        "no sign-in audit line is written: {:?}",
        audit_lines(&fixture)
    );
    assert_eq!(
        fs::read(&sessions).expect("the legacy sessions file still reads"),
        seeded_before,
        "the console never rewrote the legacy sessions file"
    );
    assert_eq!(
        fs::read(&login_code).expect("the legacy login code still reads"),
        code_before,
        "the console never spent or rewrote the legacy login code"
    );
    // Recursively, under the whole data directory: the console created no `sessions.json` of its
    // own (the one above is the legacy row this test wrote).
    let mut found = Vec::new();
    let mut stack = vec![data.clone()];
    while let Some(directory) = stack.pop() {
        for entry in fs::read_dir(&directory).expect("the data directory reads") {
            let entry = entry.expect("a directory entry");
            let path = entry.path();
            if entry.file_type().expect("a file type").is_dir() {
                stack.push(path);
            } else if path.file_name().is_some_and(|name| name == "sessions.json") {
                found.push(path);
            }
        }
    }
    assert_eq!(
        found,
        vec![sessions.clone()],
        "only the legacy file this test seeded exists; no sign-in wrote a second one"
    );

    // Restarting the console changes nothing either: stale rows stay unread, the file stays put.
    let restarted = fixture.restart();
    let (status, _) = send(
        restarted.router(),
        Request::builder()
            .method("GET")
            .uri("/installer")
            .header(header::AUTHORIZATION, format!("Bearer {stale_token}"))
            .body(Body::empty())
            .expect("the request builds"),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "a restart does not read the legacy sessions file"
    );
    assert_eq!(
        fs::read(&sessions).expect("the legacy sessions file still reads"),
        seeded_before,
        "a restart never rewrites the legacy sessions file"
    );
}

// ---- the release installer the console was given ---------------------------------------------

/// The bytes a test installer carries: not JSON, so a route that parsed them would fail loudly.
const INSTALLER_BYTES: &[u8] = b"MZ\x90\x00summrise setup fixture";

/// Place one installer in the fixture's data directory, exactly where the deployment puts it.
fn write_installer(data: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let directory = data.join("installer");
    fs::create_dir_all(&directory).expect("the installer directory is creatable");
    let path = directory.join(name);
    fs::write(&path, bytes).expect("the fixture installer is written");
    path
}

/// Set a fixture's modification time. The selection rule is the newest mtime, and a test that
/// depended on the filesystem clock ticking between two writes would be a race.
fn set_modified(path: &Path, seconds: u64) {
    let file = fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("the fixture opens for its mtime");
    file.set_times(fs::FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(seconds)))
        .expect("the fixture's mtime is settable");
}

/// `/installer` states the file, its version from the filename and the hash of the bytes it would
/// serve; `/installer/download` serves exactly those bytes, as an attachment, behind the operator's
/// session and under the console's `no-store`.
#[tokio::test]
async fn the_installer_routes_report_and_serve_the_file_the_console_was_given() {
    let fixture = Fixture::new("installer-facts");
    write_installer(
        &fixture.config.data,
        "SummriseSetup-0.3.9.exe",
        INSTALLER_BYTES,
    );

    let (status, headers, body) =
        send_with_headers(fixture.app(), with_entry_principal(get("/installer"))).await;
    assert_eq!(status, StatusCode::OK, "the facts: {body}");
    assert_eq!(body["available"], json!(true), "{body}");
    assert_eq!(body["filename"], json!("SummriseSetup-0.3.9.exe"));
    assert_eq!(
        body["version"],
        json!("0.3.9"),
        "the version is the filename's, never the bytes'"
    );
    assert_eq!(body["size_bytes"], json!(INSTALLER_BYTES.len()));
    let digest = Sha256::digest(INSTALLER_BYTES);
    assert_eq!(
        body["sha256"],
        json!(hex(&digest)),
        "the hash is over the bytes the download serves"
    );
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("no-store"),
        "an installer's facts are as fresh as the directory"
    );

    let (status, headers, bytes) = send_bytes(
        fixture.app(),
        with_entry_principal(get("/installer/download")),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, INSTALLER_BYTES, "the download is the exact file");
    assert_eq!(
        headers
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some("application/octet-stream")
    );
    assert_eq!(
        headers
            .get(header::CONTENT_DISPOSITION)
            .and_then(|value| value.to_str().ok()),
        Some("attachment; filename=\"SummriseSetup-0.3.9.exe\"")
    );
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("no-store")
    );
    // One file was read twice: the facts and the bytes describe the same answer.
    assert_eq!(body["size_bytes"], json!(bytes.len()));
}

/// No installer directory is the normal state of a console whose deployment has not staged one:
/// the facts say so and the download is a JSON 404, never a 500 or an empty file.
#[tokio::test]
async fn with_no_installer_the_routes_say_so_instead_of_failing() {
    let fixture = Fixture::new("installer-missing");

    let (status, _, body) =
        send_with_headers(fixture.app(), with_entry_principal(get("/installer"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({ "available": false }));

    let (status, headers, body) = send_with_headers(
        fixture.app(),
        with_entry_principal(get("/installer/download")),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body, json!({ "error": "no_installer" }));
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("no-store"),
        "a refusal is never what a browser shows after the operator signs in"
    );
}

/// Two staged releases are one answer: the newest modification time wins, even when its filename
/// would sort or compare older, and the download serves that same file.
#[tokio::test]
async fn the_newest_installer_by_mtime_is_the_one_both_routes_answer_with() {
    let fixture = Fixture::new("installer-newest");
    let older = write_installer(
        &fixture.config.data,
        "SummriseSetup-9.9.9.exe",
        b"the older release",
    );
    let newer = write_installer(
        &fixture.config.data,
        "SummriseSetup-0.0.1.exe",
        b"the newer release",
    );
    set_modified(&older, 1_000);
    set_modified(&newer, 2_000);

    let (status, _, body) =
        send_with_headers(fixture.app(), with_entry_principal(get("/installer"))).await;
    assert_eq!(status, StatusCode::OK, "the facts: {body}");
    assert_eq!(body["filename"], json!("SummriseSetup-0.0.1.exe"));
    assert_eq!(body["version"], json!("0.0.1"));
    assert_eq!(body["size_bytes"], json!(b"the newer release".len()));

    let (status, _, bytes) = send_bytes(
        fixture.app(),
        with_entry_principal(get("/installer/download")),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, b"the newer release");
}

/// Both routes are the operator's: an anonymous read of either gets no facts and no bytes,
/// and the entry principal the entry dispatch verified in-process opens both. No header, cookie or
/// bearer can stand in for it.
#[tokio::test]
async fn the_installer_routes_need_the_entry_principal() {
    let fixture = Fixture::new("installer-auth");
    write_installer(
        &fixture.config.data,
        "SummriseSetup-0.3.9.exe",
        INSTALLER_BYTES,
    );

    let (status, _, body) = send_with_headers(fixture.app(), get("/installer")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"], json!("unauthorized"));

    let (status, _, _) = send_bytes(fixture.app(), get("/installer/download")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _, body) =
        send_with_headers(fixture.app(), with_entry_principal(get("/installer"))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["available"], json!(true));
    let (status, _, bytes) = send_bytes(
        fixture.app(),
        with_entry_principal(get("/installer/download")),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, INSTALLER_BYTES);
}
