//! `POST /ops/takeover` — an operator's auditable ownership claim on the live viewport.
//!
//! The receipt is read back from the audit file after the line is written. No request field is
//! echoed as "applied": a device ownership switch is a fact only the device can report.

use axum::body::Bytes;
use axum::extract::{Extension, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use super::super::AppState;
use super::capability::authorize_action;
use super::{OpsMode, Viewer};

/// A bounded device id, a bounded lease and an **explicit** confirmation. Nothing defaults to
/// "confirmed": a client cannot take ownership by omitting the field.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct TakeoverParams {
    pub(crate) target: Option<String>,
    pub(crate) lease_ms: Option<u64>,
    pub(crate) confirm: Option<bool>,
}

/// Only a JSON object of these fields is a takeover request. Reuse the same shape in the handler
/// and in tests so a malformed body can never be mistaken for a confirmation.
pub(crate) fn parse_body(bytes: &[u8]) -> Option<TakeoverParams> {
    serde_json::from_slice::<TakeoverParams>(bytes).ok()
}

const MAX_TARGET_LEN: usize = 128;
const MAX_LEASE_MS: u64 = 600_000;

#[derive(Clone, Copy, Debug)]
enum Denial {
    Disabled,
    NoGrant,
    NoConfirm,
    Invalid(&'static str),
    AuditFailed,
}

impl Denial {
    fn status(self) -> StatusCode {
        match self {
            Self::Disabled => StatusCode::SERVICE_UNAVAILABLE,
            Self::AuditFailed => StatusCode::INTERNAL_SERVER_ERROR,
            Self::NoGrant | Self::NoConfirm | Self::Invalid(_) => StatusCode::FORBIDDEN,
        }
    }

    fn code(self) -> &'static str {
        match self {
            Self::Disabled => "ops_disabled",
            Self::NoGrant => "capability_refused",
            Self::NoConfirm => "confirmation_required",
            Self::Invalid(_) => "invalid_takeover",
            Self::AuditFailed => "audit_unavailable",
        }
    }

    fn detail(self) -> Option<&'static str> {
        match self {
            Self::Invalid(detail) => Some(detail),
            _ => Some(self.code()),
        }
    }

    fn required(self) -> Option<&'static str> {
        match self {
            Self::NoGrant => Some(Viewer::TAKEOVER),
            _ => None,
        }
    }
}

/// Every refusal is audited, but never carries a body, a target or a lease: those are request
/// fields, and the audit line is a fact about the decision.
async fn refusal(audit: &crate::audit::Audit, now_ms: u64, denial: Denial) -> Response {
    let mut body = json!({ "error": denial.code() });
    if let Some(grant) = denial.required() {
        body["required"] = json!(grant);
    }
    let _ = audit
        .append(&crate::audit::Entry {
            ts_ms: now_ms,
            kind: "ops_takeover_denied",
            device_id: None,
            status: denial.status().as_u16(),
            detail: denial.detail(),
            tool: None,
            txn: None,
            token_id: None,
            caller: Some(crate::audit::Caller::Client),
            machine_seq: None,
            trace: None,
            actor: None,
        })
        .await;
    (denial.status(), Json(body)).into_response()
}

/// Pure apart from the audit file: everything the receipt says is either a validated parameter or
/// a line that was actually read back from `audit.jsonl`.
pub(crate) async fn answer(
    audit: &crate::audit::Audit,
    now_ms: u64,
    mode: OpsMode,
    viewer: &Viewer,
    params: &TakeoverParams,
    trace: &str,
) -> Response {
    let target = params.target.as_deref().filter(|value| {
        !value.is_empty() && value.len() <= MAX_TARGET_LEN && !value.chars().any(char::is_control)
    });
    let lease_ms = params
        .lease_ms
        .filter(|value| *value >= 1 && *value <= MAX_LEASE_MS);
    let denial = if mode != OpsMode::Local {
        Some(Denial::Disabled)
    } else if authorize_action(viewer, Viewer::TAKEOVER).is_err() {
        Some(Denial::NoGrant)
    } else if params.confirm != Some(true) {
        Some(Denial::NoConfirm)
    } else if target.is_none() || lease_ms.is_none() {
        Some(Denial::Invalid("invalid_takeover"))
    } else {
        None
    };
    if let Some(denial) = denial {
        return refusal(audit, now_ms, denial).await;
    }

    let appended = audit
        .append(&crate::audit::Entry {
            ts_ms: now_ms,
            kind: "ops_takeover",
            device_id: target,
            status: 200,
            detail: Some("takeover_recorded"),
            tool: None,
            txn: None,
            token_id: None,
            caller: Some(crate::audit::Caller::Client),
            machine_seq: None,
            trace: Some(trace),
            actor: None,
        })
        .await;
    if !appended {
        return refusal(audit, now_ms, Denial::AuditFailed).await;
    }
    let recorded = audit
        .newest(16)
        .await
        .into_iter()
        .find(|line: &Value| line["kind"] == "ops_takeover" && line["trace"] == trace);
    match recorded {
        Some(line) => (
            StatusCode::OK,
            Json(json!({
                "receipt": {
                    "kind": "ops_takeover",
                    "trace": trace,
                    "ts_ms": now_ms,
                    "status": 200,
                    "device_id": target,
                    "audited": true,
                    "recorded": line,
                },
                "viewer": viewer.id,
                "lease_ms": lease_ms,
                "ownership": "requested",
                "device_ack": "pending",
            })),
        )
            .into_response(),
        None => refusal(audit, now_ms, Denial::AuditFailed).await,
    }
}

pub(crate) async fn handle(
    State(app): State<AppState>,
    Extension(viewer): Extension<Viewer>,
    body: Bytes,
) -> Response {
    let now_ms = (app.now)();
    let Some(params) = parse_body(&body) else {
        return refusal(&app.audit, now_ms, Denial::Invalid("invalid_body")).await;
    };
    // A fresh correlation id per request: the receipt's `trace` points at one real audit line,
    // even when the console clock is fixed or two operators take over in the same millisecond.
    let trace = format!(
        "ops-takeover-{}",
        crate::hex::encode(&crate::auth::random_32())
    );
    answer(&app.audit, now_ms, app.ops.mode, &viewer, &params, &trace).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::{OpsMode, Viewer};
    use crate::audit::Audit;
    use axum::http::StatusCode;
    use serde_json::Value;

    fn fixture() -> (Audit, std::path::PathBuf) {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("o1-l2-takeover-{unique}"));
        std::fs::create_dir_all(&dir).unwrap();
        (Audit::new(&dir, u64::MAX), dir)
    }

    async fn body(response: Response) -> Value {
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("takeover answers a readable body");
        serde_json::from_slice(&bytes).expect("takeover answers JSON")
    }

    #[tokio::test]
    async fn takeover_audit_rows_keep_the_legacy_entry_shape() {
        let (audit, _dir) = fixture();
        let response = answer(
            &audit,
            1_000,
            OpsMode::Local,
            &operator(),
            &params(Some(true)),
            "ops-takeover-shape",
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let lines = audit.newest(1).await;
        let keys: std::collections::BTreeSet<&str> = lines[0]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            std::collections::BTreeSet::from([
                "ts_ms",
                "kind",
                "device_id",
                "status",
                "detail",
                "caller",
                "trace",
            ]),
            "no new audit field, no body field"
        );
    }

    fn params(confirm: Option<bool>) -> TakeoverParams {
        TakeoverParams {
            target: Some("dev-a".to_owned()),
            lease_ms: Some(30_000),
            confirm,
        }
    }

    fn operator() -> Viewer {
        Viewer {
            id: "op".to_owned(),
            grants: vec![Viewer::VIEW.to_owned(), Viewer::TAKEOVER.to_owned()],
        }
    }

    #[tokio::test]
    async fn takeover_writes_an_audit_line_and_reads_the_receipt_back() {
        let (audit, _dir) = fixture();
        let response = answer(
            &audit,
            1_000,
            OpsMode::Local,
            &operator(),
            &params(Some(true)),
            "ops-takeover-1",
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let value = body(response).await;
        assert_eq!(value["receipt"]["trace"], "ops-takeover-1");
        assert_eq!(value["receipt"]["audited"], true);
        assert_eq!(value["receipt"]["recorded"]["kind"], "ops_takeover");
        assert_eq!(value["receipt"]["recorded"]["device_id"], "dev-a");
        assert_eq!(
            value["device_ack"], "pending",
            "no device proof is invented"
        );
        assert!(
            value.get("applied").is_none(),
            "no synthesized applied:true"
        );
        let lines = audit.newest(10).await;
        assert!(
            lines
                .iter()
                .any(|line| line["kind"] == "ops_takeover" && line["trace"] == "ops-takeover-1"),
            "the receipt must come from a line actually in the audit file: {lines:?}"
        );
        assert!(
            lines.iter().all(|line| line.get("body").is_none()),
            "audit lines carry no request body"
        );
    }

    #[tokio::test]
    async fn takeover_requires_explicit_confirmation_and_the_takeover_grant() {
        let (audit, _dir) = fixture();
        for confirm in [None, Some(false)] {
            let response = answer(
                &audit,
                1_000,
                OpsMode::Local,
                &operator(),
                &params(confirm),
                "ops-takeover-unconfirmed",
            )
            .await;
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
            let value = body(response).await;
            assert_eq!(value["error"], "confirmation_required");
            assert!(value.get("receipt").is_none(), "a refusal has no receipt");
        }
        let reader = Viewer {
            id: "reader".to_owned(),
            grants: vec![Viewer::REDACTED.to_owned()],
        };
        let response = answer(
            &audit,
            1_000,
            OpsMode::Local,
            &reader,
            &params(Some(true)),
            "ops-takeover-nogran",
        )
        .await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let value = body(response).await;
        assert_eq!(value["error"], "capability_refused");
        assert_eq!(value["required"], Viewer::TAKEOVER);
        assert!(value.get("receipt").is_none());
        let lines = audit.newest(10).await;
        assert!(
            lines
                .iter()
                .any(|line| line["kind"] == "ops_takeover_denied"),
            "denials are audited too"
        );
    }

    #[tokio::test]
    async fn takeover_is_off_unless_the_flag_is_local() {
        let (audit, _dir) = fixture();
        for mode in [OpsMode::Off, OpsMode::Relay] {
            let response = answer(
                &audit,
                1_000,
                mode,
                &operator(),
                &params(Some(true)),
                "ops-takeover-off",
            )
            .await;
            assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
            let value = body(response).await;
            assert_eq!(value["error"], "ops_disabled");
            assert!(value.get("receipt").is_none());
        }
    }

    #[tokio::test]
    async fn malformed_takeover_input_never_produces_a_receipt() {
        let (audit, _dir) = fixture();
        assert!(parse_body(b"not-json").is_none());
        assert!(
            parse_body(b"{}").is_some(),
            "absent fields are refused later"
        );
        for bad in [
            params(None),
            TakeoverParams {
                target: Some(String::new()),
                ..params(Some(true))
            },
            TakeoverParams {
                target: Some("x".repeat(129)),
                ..params(Some(true))
            },
            TakeoverParams {
                lease_ms: Some(0),
                ..params(Some(true))
            },
            TakeoverParams {
                lease_ms: Some(600_001),
                ..params(Some(true))
            },
        ] {
            let response = answer(
                &audit,
                1_000,
                OpsMode::Local,
                &operator(),
                &bad,
                "ops-takeover-bad",
            )
            .await;
            assert!(response.status().is_client_error());
            let value = body(response).await;
            assert!(value.get("receipt").is_none(), "{bad:?}");
        }
    }
}
