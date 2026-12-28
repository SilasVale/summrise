//! The local page's update/rollback reads and the supported "restore the previous version" action.
//!
//! `GET /api/local/update` is the read-only fact the "更新与回滚" settings tab shows: the launcher's
//! current/previous pointers and whether the previous version can be restored. `POST
//! /api/local/update/rollback` asks the launcher to switch back through the same verified handoff
//! the updater uses (`--apply` on the existing `versions/<previous>/` pair): the launcher re-verifies
//! the signed sidecar, probes the candidate on a scratch port, stops the owner, moves
//! `current.txt`/`previous.txt` and starts the older build again. The running process may exit
//! while the request is in flight; a failure before the switch answers a structured refusal and
//! leaves `current.txt` untouched.
//!
//! Both routes live inside the local browser gate (`router.rs`): loopback peer, loopback Host,
//! same-origin on the POST. No group route mirrors them and no AI tool reaches them. The launcher
//! owns the pointer transaction and the rollback guard; this module never edits `current.txt` or
//! `previous.txt` itself.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use axum::extract::{ConnectInfo, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use super::AppState;
use crate::operator::events::{self, EmittedRow};
use crate::store::PointerVersion;
use crate::update::{
    hand_off, version_dir, HandoffOptions, Sidecar, Staged, StagedRelease, APP_EXE, VERSION_SIDECAR,
};

/// One rollback handoff per process. A browser may retry a POST whose response was lost while
/// the service was restarting (Chromium retries an empty-body request on a reused connection);
/// the retry must not start a second launcher handoff or audit a second request. The launcher
/// still owns the pointer transaction and its own guard; this only makes the HTTP action
/// idempotent while the first handoff is in flight or has been accepted.
#[derive(Clone, Debug, PartialEq, Eq)]
enum RollbackPhase {
    Idle,
    InFlight { version: String },
    HandedOff { version: String },
}

static ROLLBACK_PHASE: OnceLock<Mutex<RollbackPhase>> = OnceLock::new();

fn rollback_phase() -> &'static Mutex<RollbackPhase> {
    ROLLBACK_PHASE.get_or_init(|| Mutex::new(RollbackPhase::Idle))
}

/// Claim the single rollback slot for `version`. `Ok(())` means this request owns the handoff;
/// `Err((version, in_progress))` is a duplicate that should answer idempotently.
fn claim_rollback(version: &str) -> Result<(), (String, bool)> {
    let mut phase = rollback_phase()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    match &*phase {
        RollbackPhase::Idle => {
            *phase = RollbackPhase::InFlight {
                version: version.to_owned(),
            };
            Ok(())
        }
        RollbackPhase::InFlight { version } => Err((version.clone(), true)),
        RollbackPhase::HandedOff { version } => Err((version.clone(), false)),
    }
}

fn release_rollback(handed_off: bool, version: &str) {
    let mut phase = rollback_phase()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *phase = if handed_off {
        RollbackPhase::HandedOff {
            version: version.to_owned(),
        }
    } else {
        RollbackPhase::Idle
    };
}

/// Releases an uncommitted claim on every early return or panic; `finish` records the outcome.
struct RollbackClaim {
    version: String,
    done: bool,
}

impl RollbackClaim {
    fn acquire(version: &str) -> Result<Self, (String, bool)> {
        claim_rollback(version).map(|()| Self {
            version: version.to_owned(),
            done: false,
        })
    }

    fn finish(mut self, handed_off: bool) {
        self.done = true;
        release_rollback(handed_off, &self.version);
    }
}

impl Drop for RollbackClaim {
    fn drop(&mut self) {
        if !self.done {
            release_rollback(false, &self.version);
        }
    }
}

fn rollback_handed_off(version: &str, in_progress: bool, deduplicated: bool) -> Response {
    no_store(
        Json(json!({
            "status": "rollback_handed_off",
            "version": version,
            "in_progress": in_progress,
            "deduplicated": deduplicated,
        }))
        .into_response(),
    )
}

/// One previous version the launcher can actually restore.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RollbackTarget {
    pub(super) version: String,
    pub(super) dir: PathBuf,
    pub(super) sidecar: PathBuf,
    pub(super) sha256: String,
}

/// Why the previous version cannot be restored, before touching the launcher.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RollbackRefusal {
    NoPreviousVersion,
    UnusablePointer,
    UnreadableSidecar,
    SidecarMismatch,
    MissingArtifact,
}

impl RollbackRefusal {
    fn code(self) -> &'static str {
        match self {
            Self::NoPreviousVersion => "no_previous_version",
            Self::UnusablePointer => "previous_pointer_unusable",
            Self::UnreadableSidecar => "previous_sidecar_unreadable",
            Self::SidecarMismatch => "previous_sidecar_mismatch",
            Self::MissingArtifact => "previous_artifact_missing",
        }
    }

    fn message(self) -> &'static str {
        match self {
            Self::NoPreviousVersion => {
                "this install has no previous version recorded; nothing was changed"
            }
            Self::UnusablePointer => {
                "the previous-version pointer is unusable; nothing was changed"
            }
            Self::UnreadableSidecar => {
                "the previous version's signed facts could not be read; nothing was changed"
            }
            Self::SidecarMismatch => {
                "the previous version's signed facts name a different version; nothing was changed"
            }
            Self::MissingArtifact => {
                "the previous version's executable is not on disk; nothing was changed"
            }
        }
    }

    fn status(self) -> StatusCode {
        match self {
            Self::NoPreviousVersion
            | Self::UnusablePointer
            | Self::UnreadableSidecar
            | Self::SidecarMismatch
            | Self::MissingArtifact => StatusCode::CONFLICT,
        }
    }
}

/// Resolve the launcher's `previous.txt` to the version directory and signed sidecar the launcher
/// will accept. Pure, so the refusal paths are testable without a launcher process.
pub(super) fn rollback_target(install: &Path) -> Result<RollbackTarget, RollbackRefusal> {
    let version = match crate::store::read_pointer(install, crate::store::PREVIOUS_POINTER) {
        PointerVersion::Version(version) => version,
        PointerVersion::Missing => return Err(RollbackRefusal::NoPreviousVersion),
        PointerVersion::Unusable => return Err(RollbackRefusal::UnusablePointer),
    };
    let dir = version_dir(install, &version);
    let sidecar_path = dir.join(VERSION_SIDECAR);
    let text =
        std::fs::read_to_string(&sidecar_path).map_err(|_| RollbackRefusal::UnreadableSidecar)?;
    let sidecar: Sidecar =
        serde_json::from_str(&text).map_err(|_| RollbackRefusal::UnreadableSidecar)?;
    if sidecar.version != version {
        return Err(RollbackRefusal::SidecarMismatch);
    }
    if !dir.join(APP_EXE).is_file() {
        return Err(RollbackRefusal::MissingArtifact);
    }
    Ok(RollbackTarget {
        version,
        dir,
        sidecar: sidecar_path,
        sha256: sidecar.sha256,
    })
}

/// `GET /api/local/update`: current/previous facts and the rollback eligibility for this install.
pub(super) async fn local_update_state(
    State(_app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
) -> Response {
    if !peer.ip().is_loopback() {
        return refusal(StatusCode::FORBIDDEN, "loopback_only", "loopback page only");
    }
    let install = match crate::updater::install_root() {
        Ok(install) => install,
        Err(error) => {
            return no_store(
                Json(json!({
                    "current": Value::Null,
                    "previous": Value::Null,
                    "can_rollback": false,
                    "reason": format!("install root unavailable: {error}"),
                }))
                .into_response(),
            )
        }
    };
    let state = crate::host::update_state(&install);
    let target = rollback_target(&install);
    let previous = state.get("previous").cloned().unwrap_or(Value::Null);
    let can_rollback = target.is_ok();
    no_store(
        Json(json!({
            "current": state.get("current").cloned().unwrap_or(Value::Null),
            "previous": previous,
            "can_rollback": can_rollback,
            "rollback_version": target.as_ref().ok().map(|target| target.version.clone()),
            "reason": target.as_ref().err().map(|refusal| refusal.code()),
            "install_root": install.display().to_string(),
        }))
        .into_response(),
    )
}

/// `POST /api/local/update/rollback`: hand the previous version to the launcher's verified apply.
pub(super) async fn local_rollback(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
) -> Response {
    if !peer.ip().is_loopback() {
        return refusal(StatusCode::FORBIDDEN, "loopback_only", "loopback page only");
    }
    let phase = {
        let phase = rollback_phase()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        phase.clone()
    };
    match phase {
        RollbackPhase::InFlight { version } => return rollback_handed_off(&version, true, true),
        RollbackPhase::HandedOff { version } => return rollback_handed_off(&version, false, true),
        RollbackPhase::Idle => {}
    }
    let install = match crate::updater::install_root() {
        Ok(install) => install,
        Err(error) => {
            return refusal(
                StatusCode::INTERNAL_SERVER_ERROR,
                "install_root_unavailable",
                &format!("the install root could not be located: {error}"),
            )
        }
    };
    let target = match rollback_target(&install) {
        Ok(target) => target,
        Err(refusal_error) => {
            return refusal(
                refusal_error.status(),
                refusal_error.code(),
                refusal_error.message(),
            )
        }
    };
    let claim = match RollbackClaim::acquire(&target.version) {
        Ok(claim) => claim,
        Err((version, in_progress)) => return rollback_handed_off(&version, in_progress, true),
    };
    let current = crate::host::update_state(&install)
        .get("current")
        .and_then(|current| current.get("version"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let row = EmittedRow::new(
        "update.rollback_requested",
        "local",
        app.operator.device_id(),
        json!({
            "from": current,
            "to": target.version,
            "install_root": install.display().to_string(),
        }),
    );
    if !events::emit(
        app.audit.as_ref(),
        app.bus.as_deref(),
        row,
        crate::http::now_ms(),
    )
    .await
    {
        claim.finish(false);
        return refusal(
            StatusCode::SERVICE_UNAVAILABLE,
            "audit_unavailable",
            "the audit log is not writable; the rollback was not requested and nothing changed",
        );
    }
    let staged = StagedRelease {
        version: target.version.clone(),
        sha256: target.sha256.clone(),
        staged: Staged::Version {
            dir: target.dir.clone(),
            sidecar: target.sidecar.clone(),
        },
    };
    // Rollback must accept a Setup-installed previous version, whose first-generation sidecar is
    // signed by the launcher key: `--install-version ... --restart` takes both keys and still
    // stops/starts the owner, whereas `--apply` takes the release key only.
    let options = HandoffOptions::rollback()
        .with_data(Some(app.data.clone()))
        .with_port(Some(app.port));
    match hand_off(&install, &staged, &options) {
        Ok(handoff) => {
            claim.finish(true);
            let body = json!({
                "status": "rollback_handed_off",
                "version": target.version,
                "handoff": format!("{handoff:?}"),
                "in_progress": false,
                "deduplicated": false,
            });
            no_store(Json(body).into_response())
        }
        Err(error) => {
            claim.finish(false);
            refusal(
                StatusCode::BAD_GATEWAY,
                "rollback_failed",
                &format!("the launcher refused the rollback: {error}"),
            )
        }
    }
}

fn refusal(status: StatusCode, code: &'static str, message: &str) -> Response {
    no_store(
        (
            status,
            Json(json!({
                "error": { "code": code, "message": message },
                "code": code,
                "message": message,
            })),
        )
            .into_response(),
    )
}

fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    /// Serializes the tests that touch the process-wide rollback claim slot: a claim held by one
    /// test would otherwise answer a parallel test's POST idempotently instead of exercising the
    /// request's own path.
    static ROLLBACK_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    fn pointer(install: &Path, name: &str, value: &str) {
        std::fs::write(install.join(name), format!("{value}\n")).expect("pointer writable");
    }

    fn sidecar_text(version: &str, sha: &str) -> String {
        serde_json::to_string(&Sidecar {
            version: version.to_owned(),
            channel: "canary".to_owned(),
            sha256: sha.to_owned(),
            signature: "00".repeat(64),
        })
        .expect("sidecar serialises")
    }

    fn versioned_install(label: &str) -> (TempDir, PathBuf) {
        let dir = TempDir::new(label);
        let install = dir.join("install");
        std::fs::create_dir_all(&install).expect("install root");
        pointer(&install, "current.txt", "2.2.16");
        pointer(&install, "previous.txt", "2.2.15");
        let previous = version_dir(&install, "2.2.15");
        std::fs::create_dir_all(&previous).expect("previous version directory");
        std::fs::write(previous.join(APP_EXE), b"fake previous exe").expect("previous exe");
        std::fs::write(
            previous.join(VERSION_SIDECAR),
            sidecar_text("2.2.15", &"ab".repeat(32)),
        )
        .expect("previous sidecar");
        (dir, install)
    }

    #[test]
    fn rollback_target_resolves_previous_pointer_and_signed_facts() {
        let (_dir, install) = versioned_install("rollback-target-ok");
        let target = rollback_target(&install).expect("a complete previous version is restorable");
        assert_eq!(target.version, "2.2.15");
        assert_eq!(target.dir, version_dir(&install, "2.2.15"));
        assert_eq!(target.sha256, "ab".repeat(32));
    }

    #[test]
    fn a_duplicate_rollback_request_is_deduplicated_and_a_failed_handoff_frees_the_slot() {
        let _lock = ROLLBACK_TEST_LOCK.blocking_lock();
        release_rollback(false, "");
        let claim = RollbackClaim::acquire("2.2.15").expect("first request owns the handoff");
        assert_eq!(
            RollbackClaim::acquire("2.2.15").err(),
            Some(("2.2.15".to_owned(), true)),
            "a retry while the first handoff is in flight is answered idempotently"
        );
        claim.finish(true);
        assert_eq!(
            RollbackClaim::acquire("2.2.15").err(),
            Some(("2.2.15".to_owned(), false)),
            "a retry after the handoff was accepted is answered idempotently"
        );
        release_rollback(false, "");
        let retry = RollbackClaim::acquire("2.2.15").expect("a failed handoff can be retried");
        retry.finish(false);
        assert!(
            RollbackClaim::acquire("2.2.15").is_ok(),
            "a failed attempt leaves the slot free for a real retry"
        );
        release_rollback(false, "");
    }

    #[test]
    fn rollback_target_refuses_a_missing_pointer() {
        let dir = TempDir::new("rollback-target-missing");
        let install = dir.join("install");
        std::fs::create_dir_all(&install).expect("install root");
        assert_eq!(
            rollback_target(&install),
            Err(RollbackRefusal::NoPreviousVersion)
        );
    }

    #[test]
    fn rollback_target_refuses_a_missing_executable_or_mismatched_sidecar() {
        let (_dir, install) = versioned_install("rollback-target-missing-exe");
        std::fs::remove_file(version_dir(&install, "2.2.15").join(APP_EXE)).expect("remove exe");
        assert_eq!(
            rollback_target(&install),
            Err(RollbackRefusal::MissingArtifact)
        );

        let (_dir, install) = versioned_install("rollback-target-mismatch");
        std::fs::write(
            version_dir(&install, "2.2.15").join(VERSION_SIDECAR),
            sidecar_text("9.9.9", &"ab".repeat(32)),
        )
        .expect("write mismatched sidecar");
        assert_eq!(
            rollback_target(&install),
            Err(RollbackRefusal::SidecarMismatch)
        );
    }

    #[tokio::test]
    async fn update_state_is_loopback_only_and_reports_no_previous_on_this_test_install() {
        let fixture = crate::http::tests::fixture("local-update-state", None);
        let mut request = axum::http::Request::builder()
            .method("GET")
            .uri("/api/local/update")
            .body(axum::body::Body::empty())
            .expect("request");
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 23456))));
        let (status, body) = crate::http::tests::send(fixture.app(), request).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["can_rollback"], false);
        assert!(body["reason"].is_string() || body["reason"].is_null());
    }

    #[tokio::test]
    async fn rollback_refuses_this_test_install_without_previous_version() {
        let _lock = ROLLBACK_TEST_LOCK.lock().await;
        let fixture = crate::http::tests::fixture("local-rollback-refusal", None);
        let request = axum::http::Request::builder()
            .method("POST")
            .uri("/api/local/update/rollback")
            .header(header::CONTENT_TYPE, "application/json")
            .header("sec-fetch-site", "same-origin")
            .body(axum::body::Body::from("{}"))
            .expect("request");
        let mut request = request;
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 23456))));
        let (status, body) = crate::http::tests::send(fixture.app(), request).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["code"], "no_previous_version");
    }

    #[tokio::test]
    async fn a_duplicate_rollback_post_is_answered_idempotently() {
        let _lock = ROLLBACK_TEST_LOCK.lock().await;
        let fixture = crate::http::tests::fixture("local-rollback-dedupe", None);

        let post = || {
            let mut request = axum::http::Request::builder()
                .method("POST")
                .uri("/api/local/update/rollback")
                .header(header::CONTENT_TYPE, "application/json")
                .header("sec-fetch-site", "same-origin")
                .body(axum::body::Body::from("{}"))
                .expect("request");
            request
                .extensions_mut()
                .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 23456))));
            request
        };

        // A retry while the first handoff is in flight answers 200 with the same version, marks
        // itself deduplicated and names the in-flight state; no second request is started.
        release_rollback(false, "");
        let claim = RollbackClaim::acquire("2.2.15").expect("first request owns the handoff");
        let (status, body) = crate::http::tests::send(fixture.app(), post()).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["status"], "rollback_handed_off", "{body}");
        assert_eq!(body["version"], "2.2.15", "{body}");
        assert_eq!(body["in_progress"], true, "{body}");
        assert_eq!(body["deduplicated"], true, "{body}");

        // A retry after the handoff was accepted is still idempotent and no longer in flight.
        claim.finish(true);
        let (status, body) = crate::http::tests::send(fixture.app(), post()).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["status"], "rollback_handed_off", "{body}");
        assert_eq!(body["in_progress"], false, "{body}");
        assert_eq!(body["deduplicated"], true, "{body}");
        release_rollback(false, "");
    }
}
