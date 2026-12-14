//! `POST /ops/takeover` — an operator's auditable ownership claim on the live viewport.
//!
//! The receipt is read back from the audit file after the line is written. No request field is
//! echoed as "applied": a device ownership switch is a fact only the device can report.

use serde::Deserialize;

#[cfg(test)]
use super::{OpsMode, Viewer};
#[cfg(test)]
use axum::response::Response;

mod denial;
mod endpoint;

pub(crate) use endpoint::{answer, handle};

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
            true,
            Some("session"),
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
                "actor",
            ]),
            "F-F: the actor is the one added field, and still no body field"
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
            true,
            Some("session"),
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
        assert_eq!(
            value["ownership"], "requested",
            "D7: the lease is recorded as a request, never as granted ownership"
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
                true,
                Some("session"),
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
            true,
            Some("session"),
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
                true,
                Some("session"),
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
                true,
                Some("session"),
            )
            .await;
            assert!(response.status().is_client_error());
            let value = body(response).await;
            assert!(value.get("receipt").is_none(), "{bad:?}");
        }
    }

    /// D8: a well-formed target that names no registered device is a 4xx refusal, not a 500 and
    /// not an audit row about a device that does not exist.
    #[tokio::test]
    async fn takeover_refuses_a_target_that_is_not_a_registered_device() {
        let (audit, _dir) = fixture();
        let response = answer(
            &audit,
            1_000,
            OpsMode::Local,
            &operator(),
            &params(Some(true)),
            "ops-takeover-unknown",
            false,
            Some("session"),
        )
        .await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let value = body(response).await;
        assert_eq!(value["error"], "invalid_takeover");
        assert!(value.get("receipt").is_none());
        let lines = audit.newest(10).await;
        assert!(
            lines.iter().any(|line| {
                line["kind"] == "ops_takeover_denied" && line["detail"] == "unknown_target"
            }),
            "the refusal is audited with its reason: {lines:?}"
        );
        assert!(
            lines.iter().all(|line| line["kind"] != "ops_takeover"),
            "no takeover row is written for a device that does not exist"
        );
    }

    /// D7: `lease_ms` is a bounded, echoed request field, not a lease. Nothing tracks ownership,
    /// expiry or conflicts, so a second takeover of the same target is accepted too. This test
    /// documents the O1 limitation; real lease enforcement belongs to the relay stage.
    #[tokio::test]
    async fn the_lease_is_recorded_as_a_request_and_not_enforced() {
        let (audit, _dir) = fixture();
        for trace in ["ops-takeover-first", "ops-takeover-second"] {
            let response = answer(
                &audit,
                1_000,
                OpsMode::Local,
                &operator(),
                &params(Some(true)),
                trace,
                true,
                Some("session"),
            )
            .await;
            assert_eq!(response.status(), StatusCode::OK);
            let value = body(response).await;
            assert_eq!(value["lease_ms"].as_u64(), Some(30_000));
            assert_eq!(value["ownership"], "requested");
            assert_eq!(value["device_ack"], "pending");
        }
    }
}
