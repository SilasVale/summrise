//! The app's swap request and the supervisor's result.
//!
//! Extracted from `lib.rs` (eighth split cut): the app writes one request file asking the
//! supervisor to swap binaries; the supervisor answers with a [`SwapResult`] written atomically.
//! [`now_ms`] is the millisecond clock both sides stamp with. Every public item is re-exported from
//! the crate root, so public paths are unchanged.

use std::io;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::{
    is_sha256_hex, read_capped, write_atomic_bytes, CappedRead, MAX_SWAP_REQUEST_BYTES,
    SWAP_REQUEST_TIMEOUT_MS,
};

/// The app's request that the supervisor perform one swap (fix design F1).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SwapRequest {
    /// Millisecond Unix time the app wrote the request.
    pub requested_at_ms: u64,
    /// The release version the app staged; must equal the sidecar's.
    pub version: String,
    /// The binary digest the app staged; must equal the sidecar's.
    pub sha256: String,
}

/// The parser's answer for a request file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SwapRequestState {
    /// No request file.
    Missing,
    /// A fresh, well-formed request.
    Valid(SwapRequest),
    /// A request past [`SWAP_REQUEST_TIMEOUT_MS`]; never retried forever.
    TooOld { request: SwapRequest, age_ms: u64 },
    /// Torn, unparsable or structurally invalid; discarded with `outcome:"refused"`.
    Invalid(String),
}

/// Parse a request from bytes and judge its age against `now_ms`.
pub fn parse_swap_request(bytes: &[u8], now_ms: u64) -> SwapRequestState {
    let request: SwapRequest = match serde_json::from_slice(bytes) {
        Ok(request) => request,
        Err(error) => return SwapRequestState::Invalid(format!("cannot parse: {error}")),
    };
    if request.version.is_empty()
        || request.version.contains('\n')
        || request.version.contains('\r')
    {
        return SwapRequestState::Invalid(format!(
            "the request's version is empty or contains a newline: {:?}",
            request.version
        ));
    }
    if !is_sha256_hex(&request.sha256) {
        return SwapRequestState::Invalid(format!(
            "the request's sha256 is not 64 hex characters: {:?}",
            request.sha256
        ));
    }
    let age_ms = now_ms.saturating_sub(request.requested_at_ms);
    if age_ms > SWAP_REQUEST_TIMEOUT_MS {
        SwapRequestState::TooOld { request, age_ms }
    } else {
        SwapRequestState::Valid(request)
    }
}

/// Read a request file and judge its age. Only "not found" means missing; any other read error is a
/// malformed request, because pretending it is absent would retry it forever.
pub fn read_swap_request(path: &Path, now_ms: u64) -> SwapRequestState {
    match read_capped(path, MAX_SWAP_REQUEST_BYTES) {
        CappedRead::Bytes(bytes) => parse_swap_request(&bytes, now_ms),
        CappedRead::Missing => SwapRequestState::Missing,
        CappedRead::Failed(message) => SwapRequestState::Invalid(message),
    }
}

/// What the supervisor did with a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwapOutcome {
    /// The new build passed both probes and is now `current`.
    Applied,
    /// The new build failed; the previous generation is `current` and is serving again.
    RolledBack,
    /// The request or its staged pair was not usable; nothing was stopped.
    Refused,
}

/// The closed set of machine-readable reasons a supervisor result may carry.
///
/// The free-text `reason` stays operator-facing; this classifier is the stable fact the device can
/// write to its audit without guessing from prose. Every spelling is fixed here, so a new launcher
/// code can be added to the vocabulary deliberately rather than leaking free text into the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasonKind {
    None,
    Request,
    Signature,
    Digest,
    Version,
    Health,
    Policy,
    Rollback,
    Unspecified,
}

impl ReasonKind {
    /// The whole vocabulary, in one place, for readers that validate the closed set.
    pub const ALL: [Self; 9] = [
        Self::None,
        Self::Request,
        Self::Signature,
        Self::Digest,
        Self::Version,
        Self::Health,
        Self::Policy,
        Self::Rollback,
        Self::Unspecified,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Request => "request",
            Self::Signature => "signature",
            Self::Digest => "digest",
            Self::Version => "version",
            Self::Health => "health",
            Self::Policy => "policy",
            Self::Rollback => "rollback",
            Self::Unspecified => "unspecified",
        }
    }
}

/// The supervisor's answer, written atomically to `<install>/swap.result.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwapResult {
    /// What happened.
    pub outcome: SwapOutcome,
    /// The release version the request named, for `applied` and `rolled_back`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The artifact's digest, when the supervisor verified one.
    ///
    /// Written for `applied` and `rolled_back` — the staged pair is verified before the swap — and
    /// for a `refused` result when validation had a verified pair to name. Absent when the request
    /// was unusable before any artifact was read. The app keys its rollback memory on this digest,
    /// so a rollback via `--apply` is recorded like any other.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// Millisecond Unix time the result was written.
    pub at_ms: u64,
    /// Why a request was refused, or why a rollback happened.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The stable classifier for the reason, written beside the free text for the device's audit.
    /// Absent means an older result; the device then records `none` for applied and `unspecified`
    /// for a refusal or rollback, never guessing a class from the free text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_kind: Option<ReasonKind>,
}

impl SwapResult {
    pub fn applied(
        version: impl Into<String>,
        sha256: impl Into<String>,
        at_ms: u64,
    ) -> SwapResult {
        SwapResult {
            outcome: SwapOutcome::Applied,
            version: Some(version.into()),
            sha256: Some(sha256.into()),
            at_ms,
            reason: None,
            reason_kind: Some(ReasonKind::None),
        }
    }

    pub fn rolled_back(
        version: impl Into<String>,
        sha256: impl Into<String>,
        at_ms: u64,
        reason: impl Into<String>,
    ) -> SwapResult {
        SwapResult {
            outcome: SwapOutcome::RolledBack,
            version: Some(version.into()),
            sha256: Some(sha256.into()),
            at_ms,
            reason: Some(reason.into()),
            reason_kind: Some(ReasonKind::Rollback),
        }
    }

    pub fn refused(at_ms: u64, reason: impl Into<String>) -> SwapResult {
        SwapResult {
            outcome: SwapOutcome::Refused,
            version: None,
            sha256: None,
            at_ms,
            reason: Some(reason.into()),
            reason_kind: Some(ReasonKind::Unspecified),
        }
    }

    /// A refusal after a staged pair verified: the digest names the artifact that was not installed.
    pub fn refused_verified(
        sha256: impl Into<String>,
        at_ms: u64,
        reason: impl Into<String>,
    ) -> SwapResult {
        SwapResult {
            outcome: SwapOutcome::Refused,
            version: None,
            sha256: Some(sha256.into()),
            at_ms,
            reason: Some(reason.into()),
            reason_kind: Some(ReasonKind::Unspecified),
        }
    }
}

/// Write a result with the same atomic discipline as every other launcher file.
pub fn write_swap_result(path: &Path, result: &SwapResult) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(result).map_err(io::Error::other)?;
    write_atomic_bytes(path, &bytes)
}

/// Millisecond Unix time, saturating at zero for a clock before the epoch.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}
