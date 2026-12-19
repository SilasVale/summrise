//! Local Access routes: known AI credentials + profiles (`GET /api/local/clients`) and the
//! per-credential tools profile switch (`POST /api/local/clients/profile`).
//!
//! Both are local-page routes under the loopback + same-origin browser gate (mounted in
//! `http/router.rs` inside `browser_routes`); every handler re-checks the loopback peer as
//! defense in depth. No group/mesh route mirrors them and no MCP tool reaches them: an AI token
//! never grants page rights. Bodies are tiny strict JSON object; the credential list shows
//! verified credentials only (the install token and fleet tokens in this device's canonical
//! group state), with `clientInfo` as display attribution only — never identity, never a policy
//! key, never authorization.

use std::net::SocketAddr;

use axum::body::Bytes;
use axum::extract::{ConnectInfo, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use summrise_core::task::LOCAL_AI_CLIENT_NAME;
use summrise_core::{Holder, HolderKind};

use super::AppState;
use crate::operator::access::{self, AccessState, AiProfile, ObservedClient};
use crate::operator::events::{self, EmittedRow};

/// Largest profile-request body accepted (bytes).
const MAX_BODY_BYTES: usize = 8 * 1024;

fn json_response(status: StatusCode, body: Value) -> Response {
    (status, Json(body)).into_response()
}

/// The closed error shape the page parses: nested `error.{code,message}` beside a top-level
/// `message`, plus optional closed extra facts (e.g. `revision`).
fn error_response(
    status: StatusCode,
    code: &'static str,
    message: impl Into<String>,
    extra: Value,
) -> Response {
    let message = message.into();
    let mut body = json!({
        "error": { "code": code, "message": message },
        "message": message,
    });
    if let Some(extra) = extra.as_object() {
        for (key, value) in extra {
            body[key] = value.clone();
            if let Some(error) = body.get_mut("error").and_then(Value::as_object_mut) {
                error.insert(key.clone(), value.clone());
            }
        }
    }
    json_response(status, body)
}

fn loopback_only(peer: SocketAddr) -> Option<Response> {
    if peer.ip().is_loopback() {
        None
    } else {
        Some(error_response(
            StatusCode::FORBIDDEN,
            "loopback_only",
            "AI clients and tool profiles answer only on this machine's loopback origin",
            Value::Null,
        ))
    }
}

/// One verified fleet token in this device's canonical group state (id + display name only; the
/// bearer and its hash are never read here).
#[derive(Clone, Debug)]
struct KnownFleetToken {
    id: String,
    name: String,
}

/// The fleet tokens known to this device: tokens in this device's explicit machine scope that
/// are neither revoked nor expired. The canonical group state is the authority; no fleet token
/// is invented from an observation or from `clientInfo`. A device without hostless state has
/// none (the install token remains the only credential).
async fn known_fleet_tokens(now_ms: i64) -> Vec<KnownFleetToken> {
    let Some(backend) = crate::group::direct_mcp::installed_backend() else {
        return Vec::new();
    };
    let Some(view) = backend.view().await else {
        return Vec::new();
    };
    let self_id = view.this_device_id.as_str();
    let mut tokens: Vec<KnownFleetToken> = view
        .snapshot
        .tokens
        .iter()
        .filter(|token| token.device_ids.iter().any(|id| id == self_id))
        .filter(|token| {
            !view.snapshot.revocations.iter().any(|revocation| {
                revocation.token_id == token.id || revocation.token_hash == token.token_hash
            })
        })
        .filter(|token| {
            !token
                .expires_at_ms
                .is_some_and(|expires| expires <= now_ms.max(0) as u64)
        })
        .map(|token| KnownFleetToken {
            id: token.id.clone(),
            name: token.name.clone(),
        })
        .collect();
    tokens.sort_by(|left, right| left.id.cmp(&right.id).then(left.name.cmp(&right.name)));
    tokens.dedup_by(|left, right| left.id == right.id);
    tokens
}

/// Whether a task belongs to the credential key's history for the Access "recent task" cell:
/// the install token owns `Holder::install()` tasks; a fleet token owns tasks begun by any
/// caller device holding that token record.
fn task_belongs_to_key(task: &crate::txns::Task, client_key: &str) -> bool {
    if client_key == "install" {
        return task.by == Holder::install();
    }
    match client_key.strip_prefix("token:") {
        Some(record_id) if !record_id.is_empty() => {
            task.by.kind == HolderKind::Token && task.by.token_record_id() == Some(record_id)
        }
        _ => false,
    }
}

/// The most recent task for one credential key (tasks are already newest-first), in the pinned
/// page shape `{task_id, title, state}`; `null` when the credential has no task yet.
fn recent_task_json(tasks: &[crate::txns::Task], client_key: &str) -> Value {
    tasks
        .iter()
        .find(|task| task_belongs_to_key(task, client_key))
        .map(|task| {
            json!({
                "task_id": task.id.as_str(),
                "title": task.title,
                "state": task.state.as_str(),
            })
        })
        .unwrap_or(Value::Null)
}

/// The display label for a client row: the captured `clientInfo` joined with its version when
/// present, else the credential's own display fallback (never a key or a secret).
fn client_label(observed: &ObservedClient, fallback: &str) -> String {
    match &observed.client {
        Some(client) => match client.version.as_deref() {
            Some(version) if !version.is_empty() => format!("{} {}", client.name, version),
            _ => client.name.clone(),
        },
        None => fallback.to_owned(),
    }
}

fn client_object(observed: &ObservedClient) -> Value {
    match &observed.client {
        Some(client) => json!({ "name": client.name, "version": client.version }),
        None => Value::Null,
    }
}

#[allow(clippy::too_many_arguments)]
fn client_row(
    client_key: &str,
    credential_kind: &'static str,
    credential_id: &str,
    observed: ObservedClient,
    profile: AiProfile,
    fallback_label: &str,
    tasks: &[crate::txns::Task],
) -> Value {
    json!({
        "client_key": client_key,
        "credential": { "kind": credential_kind, "id": credential_id },
        "label": client_label(&observed, fallback_label),
        "client": client_object(&observed),
        "connected": observed.connected,
        "tools_profile": profile.as_str(),
        "last_seen_ms": observed.last_seen_ms,
        "recent_task": recent_task_json(tasks, client_key),
    })
}

/// The `GET /api/local/clients` document: the profile tables, the install token, and every fleet
/// token known to this device. Pure over its inputs so the row building is unit-testable.
fn build_clients_document(
    access: &AccessState,
    tasks: &[crate::txns::Task],
    fleet_tokens: Vec<KnownFleetToken>,
    _now_ms: i64,
) -> Value {
    let mut clients = Vec::with_capacity(1 + fleet_tokens.len());
    clients.push(client_row(
        "install",
        "install_token",
        "install",
        access.observed.install_view(),
        access.profiles.profile_for("install"),
        LOCAL_AI_CLIENT_NAME,
        tasks,
    ));
    for token in fleet_tokens {
        let client_key = format!("token:{}", token.id);
        let fallback = {
            let name = token.name.trim();
            if name.is_empty() {
                "fleet token"
            } else {
                name
            }
        };
        clients.push(client_row(
            &client_key,
            "fleet_token",
            &token.id,
            access.observed.fleet_view(&token.id, _now_ms),
            access.profiles.profile_for(&client_key),
            fallback,
            tasks,
        ));
    }
    json!({
        "v": 1,
        "profiles": access::profiles_json(),
        "clients": clients,
    })
}

/// `GET /api/local/clients`: known verified AI credentials, the pinned profile tables, observed
/// `clientInfo`/last-seen/connected and the most recent task per credential.
pub(super) async fn list_clients(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
) -> Response {
    if let Some(refusal) = loopback_only(peer) {
        return refusal;
    }
    let now_ms = crate::http::now_ms();
    let fleet_tokens = known_fleet_tokens(now_ms).await;
    let tasks = app.txns.tasks();
    json_response(
        StatusCode::OK,
        build_clients_document(&app.operator.access, &tasks, fleet_tokens, now_ms),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProfileBody {
    client_key: String,
    profile: String,
}

/// `POST /api/local/clients/profile {client_key, profile}`: validate the credential key and
/// profile → audit `profile.updated` → atomic file commit. Only a verified credential known to
/// this device can be switched; the AI cannot reach this route (loopback + same-origin page
/// only). Answers the pinned `{client_key, tools_profile}`.
pub(super) async fn set_client_profile(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    body: Bytes,
) -> Response {
    if let Some(refusal) = loopback_only(peer) {
        return refusal;
    }
    if body.len() > MAX_BODY_BYTES {
        return error_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            "body_too_large",
            "the profile request body is too large",
            Value::Null,
        );
    }
    let mut value: Value = match serde_json::from_slice(&body) {
        Ok(value) => value,
        Err(_) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "the request body is not valid JSON",
                Value::Null,
            )
        }
    };
    if !value.is_object() {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "the request body must be one JSON object",
            Value::Null,
        );
    }
    let body: ProfileBody = match serde_json::from_value(value.take()) {
        Ok(body) => body,
        Err(_) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "the request body does not match this endpoint's fields",
                Value::Null,
            )
        }
    };
    let client_key = body.client_key.trim().to_owned();
    let Some(profile) = AiProfile::parse(&body.profile) else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_profile",
            "profile must be \"core\" or \"full\"",
            Value::Null,
        );
    };
    if let Err(error) = access::validate_client_key(&client_key) {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_client_key",
            error.message,
            Value::Null,
        );
    }
    let now_ms = crate::http::now_ms();
    let known = if client_key == "install" {
        true
    } else {
        match client_key.strip_prefix("token:") {
            Some(id) if !id.is_empty() => known_fleet_tokens(now_ms)
                .await
                .iter()
                .any(|token| token.id == id),
            _ => false,
        }
    };
    if !known {
        return error_response(
            StatusCode::NOT_FOUND,
            "client_unknown",
            "no verified credential with that client_key is known to this device",
            Value::Null,
        );
    }
    let planned = match app.operator.access.profiles.plan_set(&client_key, profile) {
        Ok(planned) => planned,
        Err(error) => {
            let status =
                StatusCode::from_u16(error.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
            return error_response(
                status,
                error.code,
                error.message,
                match error.revision {
                    Some(revision) => json!({ "revision": revision }),
                    None => Value::Null,
                },
            );
        }
    };
    let payload = json!({
        "client_key": planned.client_key,
        "tools_profile": planned.profile.as_str(),
        "previous_profile": planned.previous.as_str(),
        "revision": planned.revision,
    });
    let row = EmittedRow::new(
        "profile.updated",
        "local",
        app.operator.device_id(),
        payload,
    );
    if !events::emit(app.audit.as_ref(), app.bus.as_deref(), row, now_ms).await {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "audit_unavailable",
            "the audit log is not writable; the tool profile was not changed",
            Value::Null,
        );
    }
    if let Err(error) = app.operator.access.profiles.commit(planned, now_ms) {
        let status =
            StatusCode::from_u16(error.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        return error_response(
            status,
            error.code,
            error.message,
            match error.revision {
                Some(revision) => json!({ "revision": revision }),
                None => Value::Null,
            },
        );
    }
    json_response(
        StatusCode::OK,
        json!({ "client_key": client_key, "tools_profile": profile.as_str() }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::router;
    use crate::http::tests::{fixture, get, send, token_hex, Fixture};
    use crate::plugins::host::PluginHost;
    use crate::test_support::TempDir;
    use crate::{capabilities::terminal, restart};
    use axum::body::Body;
    use axum::extract::ConnectInfo;
    use axum::http::{header, Request};
    use axum::Router;
    use std::sync::Arc;
    use summrise_core::task::TaskOrigin;

    fn post_same_origin(uri: &str, body: Value) -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .header("sec-fetch-site", "same-origin")
            .body(Body::from(body.to_string()))
            .expect("the request builds")
    }

    fn raw_router(fixture: &Fixture) -> Router {
        router::router_with(
            &fixture.config,
            fixture.store.clone(),
            terminal::Limits::default(),
            None,
            None,
            restart::none(),
            Arc::new(PluginHost::load(&fixture.config.data)),
            None,
            "test",
        )
        .0
    }

    fn raw_post(
        uri: &str,
        body: Value,
        peer: [u8; 4],
        host: Option<&str>,
        origin: Option<&str>,
        same_site: bool,
        bearer: Option<&str>,
    ) -> Request<Body> {
        let mut builder = Request::builder()
            .method("POST")
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(host) = host {
            builder = builder.header(header::HOST, host);
        }
        if let Some(origin) = origin {
            builder = builder.header(header::ORIGIN, origin);
        }
        if same_site {
            builder = builder.header("sec-fetch-site", "same-origin");
        }
        if let Some(bearer) = bearer {
            builder = builder.header(header::AUTHORIZATION, format!("Bearer {bearer}"));
        }
        let mut request = builder
            .body(Body::from(body.to_string()))
            .expect("the request builds");
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from((peer, 23456))));
        request
    }

    fn raw_get(uri: &str, peer: [u8; 4], host: Option<&str>) -> Request<Body> {
        let mut builder = Request::builder().method("GET").uri(uri);
        if let Some(host) = host {
            builder = builder.header(header::HOST, host);
        }
        let mut request = builder.body(Body::empty()).expect("the request builds");
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from((peer, 23456))));
        request
    }

    fn audit_lines(fixture: &Fixture) -> Vec<Value> {
        std::fs::read_to_string(fixture.config.data.join("events.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .collect()
    }

    /// The closed error code of either body shape: the gate's `{"error":"code","detail":…}` or
    /// this module's `{"error":{"code","message"},"message":…}`.
    fn error_code(body: &Value) -> Option<&str> {
        body["error"]
            .as_str()
            .or_else(|| body["error"]["code"].as_str())
    }

    #[tokio::test]
    async fn clients_route_lists_install_with_pinned_profiles_and_switches_with_audit() {
        let fixture = fixture("access-clients-install", Some(&token_hex()));
        let app = fixture.app();

        // 1. The initial document: pinned tables, install credential, default core profile.
        let (status, clients) = send(app.clone(), get("/api/local/clients", None)).await;
        assert_eq!(status, StatusCode::OK, "{clients}");
        assert_eq!(clients["v"], 1);
        assert_eq!(
            clients["profiles"]["core"]["tools"],
            json!(access::AI_CORE_TOOLS),
            "the route serves the authoritative core table"
        );
        assert_eq!(
            clients["profiles"]["full"]["tools"],
            json!(access::AI_FULL_TOOLS),
            "the route serves the authoritative full table"
        );
        let rows = clients["clients"].as_array().expect("clients array");
        assert_eq!(
            rows.len(),
            1,
            "local-only device: only the install credential"
        );
        let install = &rows[0];
        assert_eq!(install["client_key"], "install");
        assert_eq!(install["credential"]["kind"], "install_token");
        assert_eq!(install["credential"]["id"], "install");
        assert_eq!(install["label"], LOCAL_AI_CLIENT_NAME);
        assert_eq!(install["client"], Value::Null);
        assert_eq!(install["connected"], false);
        assert_eq!(install["tools_profile"], "core");
        assert_eq!(install["last_seen_ms"], Value::Null);
        assert_eq!(install["recent_task"], Value::Null);

        // 2. Switch install to full: pinned answer, persisted file, audited row.
        let (status, answer) = send(
            app.clone(),
            post_same_origin(
                "/api/local/clients/profile",
                json!({ "client_key": "install", "profile": "full" }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(
            answer,
            json!({ "client_key": "install", "tools_profile": "full" })
        );
        let (_, clients) = send(app.clone(), get("/api/local/clients", None)).await;
        assert_eq!(clients["clients"][0]["tools_profile"], "full");
        let stored = std::fs::read_to_string(fixture.config.data.join(access::PROFILE_FILE))
            .expect("the profile file is written");
        let stored: Value = serde_json::from_str(&stored).expect("the profile file is JSON");
        assert_eq!(stored["v"], 1);
        assert_eq!(stored["revision"], 2);
        assert_eq!(stored["clients"]["install"], "full");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(fixture.config.data.join(access::PROFILE_FILE))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "the profile file is owner-only");
        }
        let audit = audit_lines(&fixture);
        let row = audit
            .iter()
            .find(|line| line["event"] == "profile.updated")
            .unwrap_or_else(|| panic!("a profile.updated row is written: {audit:?}"));
        assert_eq!(row["scope"], "local");
        assert_eq!(row["by"], "operator");
        assert_eq!(row["client_key"], "install");
        assert_eq!(row["tools_profile"], "full");
        assert_eq!(row["previous_profile"], "core");
        assert_eq!(row["revision"], 2);
        assert!(
            row.get("token").is_none() && row.get("arguments").is_none(),
            "the audit row carries no secret or payload: {row}"
        );

        // 3. Switching back to core is the same path and a second audit row.
        let (status, answer) = send(
            app.clone(),
            post_same_origin(
                "/api/local/clients/profile",
                json!({ "client_key": "install", "profile": "core" }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["tools_profile"], "core");
        let (_, clients) = send(app, get("/api/local/clients", None)).await;
        assert_eq!(clients["clients"][0]["tools_profile"], "core");
        assert_eq!(
            audit_lines(&fixture)
                .iter()
                .filter(|line| line["event"] == "profile.updated")
                .count(),
            2
        );
    }

    #[tokio::test]
    async fn profile_validation_is_closed_and_unknown_credentials_are_404() {
        let fixture = fixture("access-profile-validation", Some(&token_hex()));
        let app = fixture.app();

        let cases = [
            (
                json!({ "client_key": "install", "profile": "everything" }),
                StatusCode::BAD_REQUEST,
                "invalid_profile",
            ),
            (
                json!({ "client_key": "bad key!", "profile": "full" }),
                StatusCode::BAD_REQUEST,
                "invalid_client_key",
            ),
            (
                json!({ "client_key": "token:deadbeef", "profile": "full" }),
                StatusCode::NOT_FOUND,
                "client_unknown",
            ),
            (
                json!({ "client_key": "principal:abc", "profile": "full" }),
                StatusCode::NOT_FOUND,
                "client_unknown",
            ),
            (
                json!({ "client_key": "install", "profile": "full", "extra": true }),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                json!({ "client_key": "install" }),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
        ];
        for (body, expected_status, expected_code) in cases {
            let (status, answer) = send(
                app.clone(),
                post_same_origin("/api/local/clients/profile", body.clone()),
            )
            .await;
            assert_eq!(status, expected_status, "{body}: {answer}");
            assert_eq!(answer["error"]["code"], expected_code, "{body}: {answer}");
        }
        // None of the refusals wrote a profile or an audit row.
        assert!(!fixture.config.data.join(access::PROFILE_FILE).exists());
        assert!(audit_lines(&fixture).is_empty(), "no change, no audit row");
        let (_, clients) = send(app, get("/api/local/clients", None)).await;
        assert_eq!(clients["clients"][0]["tools_profile"], "core");
    }

    #[tokio::test]
    async fn the_profile_route_is_loopback_and_same_origin_only_and_the_ai_bearer_does_not_pass_it()
    {
        let fixture = fixture("access-profile-gate", Some(&token_hex()));
        let app = raw_router(&fixture);
        let body = json!({ "client_key": "install", "profile": "full" });

        // An AI client presenting the install bearer without page same-origin metadata is refused:
        // the bearer never grants page rights.
        let (status, answer) = send(
            app.clone(),
            raw_post(
                "/api/local/clients/profile",
                body.clone(),
                [127, 0, 0, 1],
                Some("127.0.0.1:7737"),
                None,
                false,
                Some(&token_hex()),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(error_code(&answer), Some("origin_not_allowed"));

        // A foreign Origin is refused even from loopback with the bearer.
        let (status, answer) = send(
            app.clone(),
            raw_post(
                "/api/local/clients/profile",
                body.clone(),
                [127, 0, 0, 1],
                Some("127.0.0.1:7737"),
                Some("http://evil.example"),
                false,
                Some(&token_hex()),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(error_code(&answer), Some("origin_not_allowed"));

        // A non-loopback Host (DNS rebinding / proxy) is refused.
        let (status, answer) = send(
            app.clone(),
            raw_post(
                "/api/local/clients/profile",
                body.clone(),
                [127, 0, 0, 1],
                Some("public.example"),
                None,
                true,
                None,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::MISDIRECTED_REQUEST, "{answer}");
        assert_eq!(error_code(&answer), Some("host_not_allowed"));

        // A remote TCP peer is refused even with a loopback Host and same-origin metadata.
        let (status, answer) = send(
            app.clone(),
            raw_post(
                "/api/local/clients/profile",
                body.clone(),
                [192, 0, 2, 10],
                Some("127.0.0.1:7737"),
                None,
                true,
                None,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(error_code(&answer), Some("loopback_only"));

        // The read route is loopback-only as well.
        let (status, answer) = send(
            app.clone(),
            raw_get(
                "/api/local/clients",
                [192, 0, 2, 10],
                Some("127.0.0.1:7737"),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(error_code(&answer), Some("loopback_only"));

        // None of the refused attempts changed anything.
        let (_, clients) = send(
            app.clone(),
            raw_get("/api/local/clients", [127, 0, 0, 1], Some("127.0.0.1:7737")),
        )
        .await;
        assert_eq!(clients["clients"][0]["tools_profile"], "core");
        assert!(
            audit_lines(&fixture).is_empty(),
            "refused requests write no audit row"
        );

        // The real local page request (loopback, loopback Host, same-origin) passes.
        let (status, answer) = send(
            app,
            raw_post(
                "/api/local/clients/profile",
                body,
                [127, 0, 0, 1],
                Some("127.0.0.1:7737"),
                None,
                true,
                None,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["tools_profile"], "full");
        assert_eq!(
            audit_lines(&fixture)
                .iter()
                .filter(|line| line["event"] == "profile.updated")
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn fleet_rows_use_the_token_profile_observation_label_and_recent_task() {
        let dir = TempDir::new("access-fleet-rows");
        let data = dir.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let access = AccessState::load(&data);
        let now = 10_000i64;
        // Token t1: initialized by a client and then called; token t2 is known but never used.
        access.observed.note_fleet_activity(
            "t1",
            summrise_core::ClientAttribution::sanitized("DeepSeek Harness", Some("0.4.0")),
            now - 5_000,
        );
        access.observed.note_fleet_activity("t1", None, now - 2_000);
        access
            .profiles
            .commit(
                access
                    .profiles
                    .plan_set("token:t1", AiProfile::Full)
                    .unwrap(),
                now - 1_000,
            )
            .unwrap();

        let txns = crate::txns::TxnRegistry::with_device("test", &"ab".repeat(32));
        let holder = Holder::direct_token("t1", &"cd".repeat(32));
        let begun = txns
            .begin_task(
                &holder,
                "Inspect the deployment",
                None,
                None,
                TaskOrigin::Api,
                None,
                None,
                now - 3_000,
            )
            .expect("the fleet task begins");
        let tasks = txns.tasks();

        let document = build_clients_document(
            &access,
            &tasks,
            vec![
                KnownFleetToken {
                    id: "t1".to_owned(),
                    name: "build-bot".to_owned(),
                },
                KnownFleetToken {
                    id: "t2".to_owned(),
                    name: "unused-token".to_owned(),
                },
            ],
            now,
        );
        let rows = document["clients"].as_array().unwrap();
        assert_eq!(rows.len(), 3);
        // Install row stays core and untouched by the fleet observations.
        assert_eq!(rows[0]["client_key"], "install");
        assert_eq!(rows[0]["tools_profile"], "core");
        // The installed fleet token: display attribution from clientInfo, profile full, active
        // within the window, and the task begun under that token record.
        assert_eq!(rows[1]["client_key"], "token:t1");
        assert_eq!(rows[1]["credential"]["kind"], "fleet_token");
        assert_eq!(rows[1]["credential"]["id"], "t1");
        assert_eq!(rows[1]["label"], "DeepSeek Harness 0.4.0");
        assert_eq!(
            rows[1]["client"],
            json!({ "name": "DeepSeek Harness", "version": "0.4.0" })
        );
        assert_eq!(rows[1]["connected"], true);
        assert_eq!(rows[1]["last_seen_ms"], now - 2_000);
        assert_eq!(rows[1]["tools_profile"], "full");
        assert_eq!(
            rows[1]["recent_task"],
            json!({
                "task_id": begun.task.id.as_str(),
                "title": "Inspect the deployment",
                "state": "running",
            })
        );
        // A known but never-observed token: unreachable profile default core, token name as the
        // display fallback, no observation and no task.
        assert_eq!(rows[2]["client_key"], "token:t2");
        assert_eq!(rows[2]["label"], "unused-token");
        assert_eq!(rows[2]["client"], Value::Null);
        assert_eq!(rows[2]["connected"], false);
        assert_eq!(rows[2]["last_seen_ms"], Value::Null);
        assert_eq!(rows[2]["tools_profile"], "core");
        assert_eq!(rows[2]["recent_task"], Value::Null);
        // clientInfo is display-only: the policy key is always the credential key.
        assert_eq!(rows[1]["client_key"], "token:t1");
    }
}
