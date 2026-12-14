//! The swap protocol: the request the supervisor polls, and the result it answers with.
//!
//! The request is written only after a verified stage, and atomically, exactly as the
//! launcher's parser expects it; a stale result is removed first so a waiter cannot mistake it
//! for this request's answer. [`await_swap_result`] reads the answer, and the outcome, reason
//! and exit code it carries are the supervisor's contract.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::helpers::{now_ms, write_atomic};
use super::release::{StageError, StagedRelease, SWAP_REQUEST, SWAP_RESULT};

/// `<install>/swap.request.json` — the request the supervisor polls.
pub fn swap_request_path(install: &Path) -> PathBuf {
    install.join(SWAP_REQUEST)
}

/// `<install>/swap.result.json` — the supervisor's answer.
pub fn swap_result_path(install: &Path) -> PathBuf {
    install.join(SWAP_RESULT)
}

/// The request document the launcher's `SwapRequest` parses: exactly these three fields.
///
/// The reader's side is the launcher's (`#[serde(deny_unknown_fields)]` there); this type only has
/// to write what that reader accepts, which the test cross-checks with `summrise_launch`.
#[derive(Serialize)]
struct SwapRequest {
    requested_at_ms: u64,
    version: String,
    sha256: String,
}

/// What the supervisor did with a request (fix design F1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwapOutcome {
    /// The new build passed both probes and is now `current`.
    Applied,
    /// The new build failed; the previous generation is `current` and is serving again.
    RolledBack,
    /// The request or its staged pair was not usable; nothing was stopped.
    Refused,
}

impl SwapOutcome {
    /// The exit code of `summrise-device --stage`, the machine-readable half of the lane contract.
    ///
    /// 0 for `applied`, 3 for `rolled_back`, 4 for `refused`. Everything else (a stage refusal, a
    /// usage error, a missing result) keeps the process's usual 1/2 codes, so a caller can tell
    /// "the supervisor decided" from "the device never asked".
    pub fn exit_code(self) -> u8 {
        match self {
            SwapOutcome::Applied => 0,
            SwapOutcome::RolledBack => 3,
            SwapOutcome::Refused => 4,
        }
    }
}

/// The closed set of machine-readable reason kinds the device will put in an audit row.
///
/// This mirrors the launcher's vocabulary by spelling, not by type: the device cannot depend on the
/// launcher in production. Deserialisation is deliberately lossy at the boundary — a code this
/// build does not know (a newer launcher's, or a legacy hand-written one) becomes [`Self::Unspecified`]
/// instead of failing the whole `swap.result.json`, so a forward-compatible reason cannot hide an
/// apply from the audit. The row still carries a value inside the closed set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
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

impl<'de> Deserialize<'de> for ReasonKind {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let code = String::deserialize(deserializer)?;
        Ok(match code.as_str() {
            "none" => Self::None,
            "request" => Self::Request,
            "signature" => Self::Signature,
            "digest" => Self::Digest,
            "version" => Self::Version,
            "health" => Self::Health,
            "policy" => Self::Policy,
            "rollback" => Self::Rollback,
            // Unknown/legacy codes are tolerated: the audit's closed set stays closed, and the rest
            // of the result still folds into state. This is the `#[serde(default)]` spirit extended
            // to a value that is present but not understood by this build.
            _ => Self::Unspecified,
        })
    }
}

impl ReasonKind {
    /// The whole vocabulary, in one place, for the closed-set contract test.
    #[cfg(test)]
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

/// The supervisor's answer, as `<install>/swap.result.json` carries it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SwapResult {
    /// What happened.
    pub outcome: SwapOutcome,
    /// The release version the request named; absent for `refused`.
    #[serde(default)]
    pub version: Option<String>,
    /// The artifact's digest, when the supervisor verified one; absent on an older result or a
    /// refusal that never reached a staged pair.
    #[serde(default)]
    pub sha256: Option<String>,
    /// Millisecond Unix time the supervisor wrote the result.
    pub at_ms: u64,
    /// Why the update rolled back or was refused; absent for `applied`.
    #[serde(default)]
    pub reason: Option<String>,
    /// The stable classifier the launcher writes beside `reason` for the audit. Absent on an older
    /// result, and unknown codes collapse to [`ReasonKind::Unspecified`] in the enum's own
    /// deserializer, so a newer launcher cannot hide an apply behind a field this build rejects.
    #[serde(default)]
    pub reason_kind: Option<ReasonKind>,
}

/// Ask the supervisor to swap, after a successful [`stage`].
///
/// A stale result is one the supervisor wrote before this request existed; it is removed first so a
/// waiter cannot mistake it for this swap's answer. The request itself is written atomically, exactly
/// as the launcher's `parse_swap_request` expects it.
pub fn request_swap(install: &Path, release: &StagedRelease) -> Result<u64, StageError> {
    let requested_at_ms = now_ms();
    discard_stale_result(install, requested_at_ms)?;

    let request = SwapRequest {
        requested_at_ms,
        version: release.version.clone(),
        sha256: release.sha256.clone(),
    };
    let document =
        serde_json::to_vec(&request).map_err(|error| StageError::Io(io::Error::other(error)))?;
    write_atomic(&swap_request_path(install), &document)?;
    Ok(requested_at_ms)
}

/// Wait up to `timeout` for the supervisor's answer to the request written at `requested_at_ms`.
///
/// A result older than the request belongs to a previous swap (the supervisor may not have removed
/// it yet); it is deleted and the wait continues. An unparsable result is never an answer either: the
/// supervisor writes atomically, so a reader that sees garbage is looking at a leftover, not a torn
/// commit, and waiting for the real one is the only way to learn the outcome.
pub fn await_swap_result(
    install: &Path,
    requested_at_ms: u64,
    timeout: Duration,
) -> Result<SwapResult, StageError> {
    let path = swap_result_path(install);
    let deadline = Instant::now() + timeout;

    loop {
        match fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<SwapResult>(&bytes) {
                Ok(result) if result.at_ms >= requested_at_ms => return Ok(result),
                Ok(_) => {
                    let _ = fs::remove_file(&path);
                }
                Err(_) => {}
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(StageError::Io(error)),
        }

        if Instant::now() >= deadline {
            return Err(StageError::NoResult(format!(
                "the supervisor did not write {} within {} ms",
                path.display(),
                timeout.as_millis()
            )));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Delete a result that cannot be this request's answer, before the request is written.
fn discard_stale_result(install: &Path, requested_at_ms: u64) -> Result<(), StageError> {
    let path = swap_result_path(install);
    match fs::read(&path) {
        Ok(bytes) => {
            let stale = match serde_json::from_slice::<SwapResult>(&bytes) {
                Ok(result) => result.at_ms < requested_at_ms,
                Err(_) => true,
            };
            if stale {
                fs::remove_file(&path)?;
            }
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(StageError::Io(error)),
    }
}
