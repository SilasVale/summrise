//! The unauthenticated status route (`/health`).
//!
//! It is the one route a supervisor and a human can read before any credential exists, so it
//! states only counts and bounded facts, never a secret. Its C4 members are the delivery
//! ledger's: how many epoch facts are owed or stuck, the longest life of an epoch-bearing
//! credential, and the feature stamps that tell a page which of them it may draw.

use axum::extract::State;
use axum::Json;
use serde::Serialize;

use crate::channels::PRESENCE_WINDOW;

use super::{lock, AppState};

#[derive(Serialize)]
pub(super) struct Health {
    status: &'static str,
    devices: usize,
    /// The devices whose channel is open right now. `devices` is how many the console knows; the
    /// difference is the answer to "is anything connected", which a count of known devices cannot
    /// give — on 2026-10-29 this field said 3 while the one device an agent talked to had been
    /// reconnecting for twenty minutes.
    online: usize,
    /// The window every `online` above was judged by. The page and the operator read the same
    /// number the console used, so "seen 2m ago" and an offline row mean the same thing on both
    /// sides.
    presence_window_ms: u64,
    /// The longest life an epoch-bearing credential may have. A revocation is only as prompt as
    /// this bound, so it is stated with the counts rather than buried in the code.
    max_epoch_credential_age_ms: u64,
    /// Epoch facts still owed to a device: a bump reached fewer devices than it should have and
    /// the console is still retrying them. Aggregate only - the per-device answer is `/fleet`.
    control_pending: usize,
    /// Owed facts that have waited past the 60 s gate. Non-zero is the one number that says a
    /// connected device is not applying its workspace's epoch, and it is never silently dropped.
    control_stuck: usize,
    uptime_s: u64,
    /// Whether Cloudflare Access is configured as an operator identity. The first thing to check when
    /// the sign-in asks for a token: with this false, it always will.
    access_configured: bool,
    /// The deepest any per-device outbound queue has been since the console started. It is a bound
    /// an operator can see, not a secret.
    max_queued_frames: usize,
    /// The label the deploy passed, or the crate version for a development start.
    version: String,
    /// What the page may rely on, as versioned capability numbers. A page reads the capability it
    /// knows and ignores the rest; absence means the console predates it, so the page takes its
    /// older path. Adding a member here is the compatible direction: an older client ignores it.
    features: HealthFeatures,
}

/// The page's capabilities, each a version number rather than a flag: a page that knows version 2
/// can still talk to a console that answers 1.
#[derive(Serialize)]
pub(super) struct HealthFeatures {
    /// `1` = the aggregate `device` argument accepts `mcp://<service>` (ADR
    /// `arch-a3-namespace-design.md` N3).
    service_uri: u32,
    /// `1` = the aggregate MCP door resolves a `mcp://<service>` argument through the P4
    /// router (the default; absent only when `SUMMRISE_P4_ROUTER=0`): the member is
    /// additive, so a page that does not see it keeps today's behavior (P4-4).
    #[serde(skip_serializing_if = "Option::is_none")]
    resolve: Option<u32>,
    /// The staged data-plane cutover: `0` legacy (the relay, and the rollback), `1` shadow
    /// (the relay answers, a route is observed), `2` cutover.
    cutover: u32,
    /// The plane a routable node-to-node call takes now: `0` the console relay, `1` the mesh
    /// route. It is `0` whenever no route can be issued, whatever the stage asks for.
    data_plane: u32,
    /// `1` = a device may be asked for its applied epoch and the console keeps a retried delivery
    /// ledger for it (C4-4/C4-6). A page that does not see it draws no epoch column.
    presence_view: u32,
    /// `1` = the delivery ledger acknowledges applied epochs and retries owed facts (C4-4).
    control_ack: u32,
    /// `1` = the console mints principal assertions (`SUMMRISE_C1_ASSERTIONS=1`), so a page may
    /// start its holder key and prove its requests. Absent when the flag is off: the member is
    /// additive, so a page that does not see it keeps today's cookie path.
    #[serde(skip_serializing_if = "Option::is_none")]
    assertion: Option<u32>,
}

/// `GET /health`: unauthenticated, and deliberately so — a supervisor and a human need one route
/// that answers before any credential has been presented. It reads only counts, never a secret.
///
/// It is control, not page: it reports the registry's count, each channel's liveness, the peak
/// outbound queue and whether Access is configured — facts the page role must not hold.
pub(super) async fn health(State(app): State<AppState>) -> Json<Health> {
    let devices = lock(&app.devices);
    let online = devices
        .list()
        .iter()
        .filter(|device| app.channels.online_for(&device.owner, &device.id))
        .count();
    let stage = crate::cutover::reported_stage();
    Json(Health {
        status: "ok",
        devices: devices.len(),
        online,
        presence_window_ms: PRESENCE_WINDOW.as_millis() as u64,
        max_epoch_credential_age_ms: summrise_core::grant::MAX_EPOCH_CREDENTIAL_AGE_MS,
        control_pending: app.channels.control_pending(),
        control_stuck: app.channels.control_stuck((app.now)()),
        uptime_s: app.started.elapsed().as_secs(),
        access_configured: app.access.is_some(),
        max_queued_frames: app.channels.peak_queued_frames(),
        version: app.version.clone(),
        features: HealthFeatures {
            service_uri: 1,
            resolve: crate::router::enabled().then_some(1),
            cutover: stage.version(),
            // With no route issuer in this build a call always takes the relay; a stage that
            // asks for the mesh is reported as requested, never served as if it were.
            data_plane: stage
                .data_plane(crate::cutover::ROUTE_ISSUER_AVAILABLE)
                .version(),
            presence_view: 1,
            control_ack: 1,
            // The mint route is mounted exactly when this is set; the page asks only when it sees
            // the capability, so a console without it never receives a holder start.
            assertion: app.c1_assertions.then_some(1),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::super::ops_http_tests::real_console;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use serde_json::{json, Value};
    use tower::ServiceExt;

    async fn health_body() -> Value {
        let console = real_console();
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

    /// C4-6: the two bounds an operator reads from `/health` are the code's own numbers, and the
    /// counts are aggregates: `online` is a subset of `devices`, never a list, and an idle console
    /// owes no epoch fact and has none stuck.
    #[tokio::test]
    async fn health_counts_are_aggregate_and_presence_window_is_bounded() {
        let body = health_body().await;
        assert_eq!(
            body["presence_window_ms"],
            json!(150_000),
            "a frame inside 150 s is presence: {body}"
        );
        assert_eq!(
            body["max_epoch_credential_age_ms"],
            json!(600_000),
            "an epoch-bearing credential may not outlive 10 min: {body}"
        );
        assert_eq!(
            body["control_pending"],
            json!(0),
            "an idle console owes no epoch fact: {body}"
        );
        assert_eq!(
            body["control_stuck"],
            json!(0),
            "nothing has waited past the 60 s gate: {body}"
        );
        assert_eq!(body["features"]["presence_view"], json!(1), "{body}");
        assert_eq!(body["features"]["control_ack"], json!(1), "{body}");
        let devices = body["devices"].as_u64().expect("a count");
        let online = body["online"].as_u64().expect("a count");
        assert!(
            online <= devices,
            "online is a subset of the known devices: {body}"
        );
    }

    /// C4-6: the new `/health` members are additive. A page written against the old answer still
    /// reads every field it knew, under the same name and type; serde ignores the members it does
    /// not name.
    #[tokio::test]
    async fn the_health_members_are_additive_so_an_old_page_ignores_them() {
        #[derive(serde::Deserialize)]
        struct OldFeatures {
            service_uri: u32,
        }
        #[derive(serde::Deserialize)]
        #[allow(dead_code)] // The old page's whole struct: parsing it is the proof, not using each field.
        struct OldHealth {
            status: String,
            devices: usize,
            online: usize,
            uptime_s: u64,
            access_configured: bool,
            max_queued_frames: usize,
            version: String,
            features: OldFeatures,
        }

        let body = health_body().await;
        let old: OldHealth =
            serde_json::from_value(body.clone()).expect("an old page reads the answer it knew");
        assert_eq!(old.status, "ok");
        assert_eq!(old.features.service_uri, 1);
        assert!(
            body.get("presence_window_ms").is_some()
                && body.get("max_epoch_credential_age_ms").is_some(),
            "the new members are present, not replacements: {body}"
        );
    }
}
