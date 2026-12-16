//! The unauthenticated status route (`/health`).
//!
//! It is the one route a supervisor and a human can read before any credential exists, so it
//! states only counts and bounded facts, never a secret. S5 P4 removed the data-plane, channel
//! and page-capability members that the retired console channel, cutover and assertion mint
//! reported: the page reads the hub entry's `/health` for those. What remains is liveness, the
//! registered-device count, uptime and the build label.

use axum::extract::State;
use axum::Json;
use serde::Serialize;

use super::{lock, AppState};

#[derive(Serialize)]
pub(super) struct Health {
    status: &'static str,
    /// How many devices the console's registry knows. A registered device is not necessarily
    /// connected; the console no longer opens channels, so it reports no online count.
    devices: usize,
    uptime_s: u64,
    /// The label the deploy passed, or the crate version for a development start.
    version: String,
}

/// `GET /health`: unauthenticated, and deliberately so — a supervisor and a human need one route
/// that answers before any credential has been presented. It reads only counts, never a secret.
pub(super) async fn health(State(app): State<AppState>) -> Json<Health> {
    let devices = lock(&app.devices);
    Json(Health {
        status: "ok",
        devices: devices.len(),
        uptime_s: app.started.elapsed().as_secs(),
        version: app.version.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::super::test_support::real_console;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use serde_json::{json, Value};
    use tower::ServiceExt;

    async fn health_body(console: &crate::Console) -> Value {
        let response = console
            .router()
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .body(Body::empty())
                    .expect("a request"),
            )
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("a bounded body");
        serde_json::from_slice(&bytes).expect("health is JSON")
    }

    /// S5 P4: `/health` is the reduced diagnostic shape. The channel, cutover and page-capability
    /// members the console no longer serves are absent (the page reads the hub entry's `/health`).
    #[tokio::test]
    async fn health_is_the_reduced_diagnostic_shape() {
        let body = health_body(&real_console()).await;
        assert_eq!(body["status"], json!("ok"));
        assert_eq!(body["devices"], json!(0));
        assert_eq!(body["version"], json!("test"));
        assert!(body["uptime_s"].as_u64().is_some());
        let mut members: Vec<&str> = body
            .as_object()
            .expect("a JSON object")
            .keys()
            .map(String::as_str)
            .collect();
        members.sort_unstable();
        assert_eq!(
            members,
            ["devices", "status", "uptime_s", "version"],
            "every member is a surviving aggregate field: {body}"
        );
        for retired in [
            "online",
            "presence_window_ms",
            "control_pending",
            "control_stuck",
            "max_queued_frames",
            "features",
            "access_configured",
        ] {
            assert!(
                body.get(retired).is_none(),
                "/health no longer names {retired}: {body}"
            );
        }
    }

    /// `/health` is public, so it may state aggregate numbers and nothing that names anything: a
    /// registered device (id and operator-given name) is in the state the answer is built from and
    /// must not appear in it.
    #[tokio::test]
    async fn health_counts_devices_without_naming_them() {
        let console = real_console();
        let key = ed25519_dalek::SigningKey::from_bytes(&[0xa1; 32]);
        let public = crate::hex::encode(key.verifying_key().as_bytes());
        let named = "DESKTOP-OPERATOR-NAMED";
        let id = crate::testing::seed_device(&console, &public, Some(named), &[0x5a; 32], 1_000)
            .await
            .expect("the test device registers");
        let workspace: Value = serde_json::from_slice(
            &std::fs::read(console.inner.data.join("workspace.json"))
                .expect("the workspace file is persisted"),
        )
        .expect("the workspace file is JSON");
        let workspace = workspace["id"].as_str().expect("a workspace id").to_owned();

        let body = health_body(&console).await;
        assert_eq!(body["devices"], json!(1), "{body}");
        let text = body.to_string();
        for secret in [workspace.as_str(), id.as_str(), public.as_str(), named] {
            assert!(
                !text.contains(secret),
                "the anonymous answer names {secret}: {text}"
            );
        }
    }
}
